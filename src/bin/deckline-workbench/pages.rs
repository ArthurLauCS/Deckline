//! 把已完成排版分段的正文按块压缩，常驻原文只留最近访问的一块。操作标题后续还会更新，保留在原行。
use crate::history::{Kind,Row};
use windows::Win32::Storage::Compression::*;

const ROWS: usize = 256;

pub(super) struct Page {
    offsets: Vec<u32>,
    bytes: Vec<u8>,
}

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

    pub(super) fn compress(data: &str, offsets: Vec<u32>) -> Option<Self> {
        // 短记录、压缩失败或压不小的内容直接用原文。
        if data.len() < 8192 { return None }
        let mut bytes = vec![0u8;data.len()];
        let mut size = 0;
        unsafe {
            let mut handle = COMPRESSOR_HANDLE::default();
            CreateCompressor(COMPRESS_ALGORITHM_XPRESS,None,&mut handle).ok()?;
            let result = Compress(handle, Some(data.as_ptr().cast()), data.len(), Some(bytes.as_mut_ptr().cast()), bytes.len(), &mut size);
            let _ = CloseCompressor(handle);
            result.ok()?;
        }
        if size + offsets.len()*4 >= data.len() { return None }
        bytes.truncate(size);
        bytes.shrink_to_fit();
        Some(Self { offsets, bytes })
    }

    pub(super) fn unpack(&self) -> Option<String> {
        let mut data = vec![0u8; *self.offsets.last()? as usize];
        let mut size = 0;
        unsafe {
            let mut handle = DECOMPRESSOR_HANDLE::default();
            CreateDecompressor(COMPRESS_ALGORITHM_XPRESS,None,&mut handle).ok()?;
            let result = Decompress(handle,Some(self.bytes.as_ptr().cast()),self.bytes.len(),Some(data.as_mut_ptr().cast()),data.len(),Some(&mut size));
            let _ = CloseDecompressor(handle);
            result.ok()?;
        }
        if size != data.len() { return None }
        String::from_utf8(data).ok()
    }
}

#[derive(Default)]
pub struct Pages {
    packed: Vec<Option<Page>>,
    hot: Option<(usize,String)>,
}

impl Pages {
    pub fn seal(&mut self, rows: &mut [Row]) {
        while self.packed.len() < rows.len()/ROWS {
            let start = self.packed.len()*ROWS;
            self.packed.push(Page::pack(&mut rows[start..start+ROWS]));
        }
    }

    pub fn text<'a>(&'a mut self, rows: &'a [Row], i: usize) -> Option<&'a str> {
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
