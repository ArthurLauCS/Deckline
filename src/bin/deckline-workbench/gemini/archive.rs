//! 直连会话的展示信息与发给模型的输入分开。图片只随加密现场保存，旧图超限时仍保留名称。
use super::*;
use std::collections::BTreeMap;
const LOCAL_LIMIT:usize=2*1024*1024;

#[derive(Default)]
pub(super) struct Archive {
    pub(super) staged:Vec<Arc<str>>,
    images:BTreeMap<usize,Vec<Arc<str>>>,
    notes:BTreeMap<usize,String>,
    details:BTreeMap<(usize,usize),String>,
    detail_bytes:usize,
}

impl Archive {
    // 只随 DPAPI 加密的工作现场保存，不进入对话输入、回执或接力。
    pub(super) fn detail(&mut self,key:(usize,usize),text:String) {
        if text.is_empty() || text.len()>LOCAL_LIMIT { return }
        self.detail_bytes+=text.len();
        if let Some(old)=self.details.insert(key,text) { self.detail_bytes-=old.len(); }
        while self.detail_bytes>LOCAL_LIMIT {
            if let Some((_,removed))=self.details.pop_first() { self.detail_bytes-=removed.len(); }
        }
    }

    pub(super) fn submitted(&mut self,i:usize) {
        let images=std::mem::take(&mut self.staged);
        if images.is_empty() { return }
        let size=images.iter().map(|s|s.len()).sum::<usize>();
        if size>LOCAL_LIMIT { return }
        let mut bytes=size+self.images.values().flatten().map(|s|s.len()).sum::<usize>();
        while bytes>LOCAL_LIMIT {
            let Some((_,removed))=self.images.pop_first() else { break };
            bytes-=removed.iter().map(|s|s.len()).sum::<usize>();
        }
        self.images.insert(i,images);
    }

    pub(super) fn save(&self,budget:&mut usize)->String {
        let notes=self.notes.iter().map(|(i,s)|format!("[{i},{}]",quote(s))).collect::<Vec<_>>().join(",");
        let mut pics=vec![];
        for (i,images) in self.images.iter().rev() {
            let size=images.iter().map(|s|s.len()).sum::<usize>();
            if size>*budget { continue }
            *budget-=size;
            let data=images.iter().map(|s|quote(s)).collect::<Vec<_>>().join(",");
            pics.push(format!("[{i},[{data}]]"));
        }
        let mut details=Vec::new();
        for ((i,n),text) in self.details.iter().rev() {
            if text.len()>*budget { continue }
            *budget-=text.len();
            details.push(format!("[{i},{n},{}]",quote(text)));
        }
        format!(r#","notes":[{notes}],"pictures":[{}],"details":[{}]"#,pics.join(","),details.join(","))
    }

    pub(super) fn load(&mut self,j:&Json,len:usize) {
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

impl Session {
    pub fn stamp(&mut self,note:&str) {
        if let Some(i)=self.turns.len().checked_sub(1) {
            self.archive.notes.insert(i,note.into());
        }
    }

    pub(super) fn replay(&self,h:&mut History,i:usize,q:&str,a:&str,tools:&[Tool]) {
        if self.receipts.get(&i).and_then(|r|r.show(q,h)).is_none() {
            h.begin_with_images(q,"Gemini",self.archive.images.get(&i).cloned().unwrap_or_default());
        }
        let mut pos=0;
        for (n,tool) in tools.iter().enumerate() {
            let mut tool=tool.clone();
            if let Some(data)=self.archive.details.get(&(i,n)) {
                tool.detail=crate::protected::read(data).unwrap_or_else(||r#"["","本轮操作详情无法解密",""]"#.into());
            }
            if let Some(end)=tool.at && let Some(chunk)=a.get(pos..end) {
                if !chunk.is_empty() { h.append(chunk); }
                pos=end;
            }
            h.operation(tool.operation(&self.link.tree));
        }
        h.append(&a[pos..]);
        h.finish(false);
        if let Some(note)=self.archive.notes.get(&i) { h.line(Kind::Label,note); }
    }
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
    let h=copy.history(Path::new("."));
    let index=|text:&str|h.rows.iter().position(|r|r.text.contains(text)).unwrap();
    assert!(index("先检查")<index("读取文件") && index("读取文件")<index("读取完毕"));
    assert!(index("读取完毕")<index("09:12:10"));
    assert!(h.rows[index("读取文件")].text.contains("code.txt") && !h.rows[index("读取文件")].text.contains("Project"));
    assert!(h.outputs[&index("读取文件")].load().unwrap().iter().any(|r|r.text=="已恢复原始输出"));
}
