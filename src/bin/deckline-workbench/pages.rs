//! 把已完成排版分段的正文按块压缩，常驻原文只留最近访问的一块。操作标题后续还会更新，保留在原行。
use crate::history::{Kind,Row};
use crate::block::Block as Page;

const ROWS: usize = 256;

impl Page {
    fn pack(rows: &mut [Row]) -> Option<Self> {
        let mut offsets = Vec::with_capacity(ROWS+1);
        let mut data = String::new();
        offsets.push(0);
        for row in rows.iter() {
            if row.kind != Kind::Tool { data.push_str(&row.text); }
            offsets.push(data.len() as u32);
        }
        let page = Self::compress(&data,offsets)?;
        for row in rows {
            if row.kind != Kind::Tool { row.text = String::new(); }
        }
        Some(page)
    }

}

#[derive(Default)]
pub struct Pages {
    packed: Vec<Option<Page>>,
    hot: Option<(usize,String)>,
    /// 已封存后又被并入派单折叠块的续行（只含前导空白与半截指令名），读取时当作空行。
    cleared: std::collections::HashSet<usize>,
    /// 07：已封存后又被改写的轮次标记（交接结果），读取时以新文字为准。
    rewritten: std::collections::HashMap<usize,String>,
}

impl Pages {
    pub fn seal(&mut self, rows: &mut [Row]) {
        while self.packed.len() < rows.len()/ROWS {
            let start = self.packed.len()*ROWS;
            self.packed.push(Page::pack(&mut rows[start..start+ROWS]));
        }
    }

    /// 已封存的行数：此前的行文字在压缩块里，不能再原地改写。
    pub fn sealed(&self) -> usize { self.packed.len()*ROWS }

    // 已压缩的正文用已有偏移量计量，不在每次发送时解压长对话。
    pub fn text_bytes(&self,rows:&[Row])->usize {
        let sealed=self.packed.iter().enumerate().map(|(i,p)|match p {
            Some(p)=>p.offsets.last().copied().unwrap_or_default() as usize,
            None=>rows[i*ROWS..(i+1)*ROWS].iter().map(|r|r.text.len()).sum(),
        }).sum::<usize>();
        sealed+rows[self.sealed()..].iter().map(|r|r.text.len()).sum::<usize>()
    }

    pub fn clear(&mut self, i: usize) { self.cleared.insert(i); }

    pub fn rewrite(&mut self, i: usize, text: String) { self.rewritten.insert(i,text); }

    pub fn text<'a>(&'a mut self, rows: &'a [Row], i: usize) -> Option<&'a str> {
        if self.cleared.contains(&i) { return Some("") }
        if let Some(text) = self.rewritten.get(&i) { return Some(text) }
        let n = i/ROWS;
        let Some(Some(page)) = self.packed.get(n) else { return Some(&rows[i].text) };
        if rows[i].kind == Kind::Tool { return Some(&rows[i].text) }
        if self.hot.as_ref().map(|(j,_)| *j) != Some(n) {
            let data = page.unpack()?;
            self.hot = Some((n,data));
        }
        let k = i%ROWS;
        self.hot.as_ref()?.1.get(page.offsets[k] as usize..page.offsets[k+1] as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jumping_between_pages_preserves_unicode_and_mutable_tool_titles() {
        let mut pages = Pages::default();
        let mut rows = Vec::new();
        let text = |i| format!("第 {i} 行 · 你好 😀 {}", "中文和代码 code() ".repeat(15));
        for i in 0..(ROWS*4+3) {
            rows.push(Row { kind: if i==5 { Kind::Tool } else { Kind::Text }, state:Default::default(), number:None, continued: false, text: text(i), details: None });
            pages.seal(&mut rows);
        }
        assert!(pages.packed.iter().all(Option::is_some));
        rows[5].text = "已返回".into();
        for i in (0..rows.len()).rev() {
            assert_eq!(pages.text(&rows,i).unwrap(), if i==5 { "已返回".to_string() } else { text(i) });
        }
    }
}
