//! 正文缓存和工具回执共用的 XPRESS 数据块。压缩句柄不随数据传递。
use windows::Win32::Storage::Compression::*;

pub(crate) struct Block {
    pub offsets:Vec<u32>,
    pub(crate) bytes:Vec<u8>,
}

// 仅工作台内存中的流式日志用带 Huffman 编码的 XPRESS，协议和正文缓存仍用原有格式。
pub(crate) struct StreamBlock(Block);

impl StreamBlock {
    pub fn compress(data:&str)->Option<Self> {
        let size=u32::try_from(data.len()).ok()?;
        Block::compress_with(data,vec![size],COMPRESS_ALGORITHM_XPRESS_HUFF).map(Self)
    }

    pub fn unpack(&self)->Option<String> { self.0.unpack_with(COMPRESS_ALGORITHM_XPRESS_HUFF) }

    #[cfg(test)]
    pub fn capacity(&self)->usize { self.0.bytes.capacity() }
}

impl Block {
    pub fn compress(data: &str, offsets: Vec<u32>) -> Option<Self> {
        Self::compress_with(data,offsets,COMPRESS_ALGORITHM_XPRESS)
    }

    fn compress_with(data:&str,offsets:Vec<u32>,algorithm:COMPRESS_ALGORITHM)->Option<Self> {
        // 短记录、压缩失败或压不小的内容直接用原文。
        if data.len() < 8192 { return None }
        let mut bytes = vec![0u8;data.len()];
        let mut size = 0;
        unsafe {
            let mut handle = COMPRESSOR_HANDLE::default();
            CreateCompressor(algorithm,None,&mut handle).ok()?;
            let result = Compress(handle, Some(data.as_ptr().cast()), data.len(), Some(bytes.as_mut_ptr().cast()), bytes.len(), &mut size);
            let _ = CloseCompressor(handle);
            result.ok()?;
        }
        if size + offsets.len()*4 >= data.len() { return None }
        bytes.truncate(size);
        bytes.shrink_to_fit();
        Some(Self { offsets, bytes })
    }

    pub fn unpack(&self) -> Option<String> {
        self.unpack_with(COMPRESS_ALGORITHM_XPRESS)
    }

    fn unpack_with(&self,algorithm:COMPRESS_ALGORITHM)->Option<String> {
        let mut data = vec![0u8; *self.offsets.last()? as usize];
        let mut size = 0;
        unsafe {
            let mut handle = DECOMPRESSOR_HANDLE::default();
            CreateDecompressor(algorithm,None,&mut handle).ok()?;
            let result = Decompress(handle,Some(self.bytes.as_ptr().cast()),self.bytes.len(),Some(data.as_mut_ptr().cast()),data.len(),Some(&mut size));
            let _ = CloseDecompressor(handle);
            result.ok()?;
        }
        if size != data.len() { return None }
        String::from_utf8(data).ok()
    }
}
