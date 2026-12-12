//! WIC 只在读取线程工作。剪贴板位图在内存中转 PNG，不写临时图片，不把磁盘路径发给服务。
use super::super::*;
use std::{ptr::null,sync::Arc};
use windows::{core::{Interface,PSTR},Win32::{
    Graphics::{Direct2D::Common::*,Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,Imaging::*},
    Security::Cryptography::{CryptBinaryToStringA,CRYPT_STRING_BASE64,CRYPT_STRING_NOCRLF},
}};

pub struct Picture {
    pub url: Arc<str>,
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub original: (u32,u32),
}

impl Picture {
    pub fn bitmap(&self,gfx:&Gfx) -> Result<ID2D1Bitmap1> {
        let props=D2D1_BITMAP_PROPERTIES1 {
            pixelFormat:D2D1_PIXEL_FORMAT { format:DXGI_FORMAT_B8G8R8A8_UNORM,alphaMode:D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX:96.,dpiY:96.,..Default::default()
        };
        unsafe { gfx.dc.CreateBitmap(D2D_SIZE_U { width:self.width,height:self.height },Some(self.pixels.as_ptr().cast()),self.width*4,&props) }
    }
}

// CF_DIB 没有 BMP 的文件头。这里只接收未压缩的常用桌面位图或带颜色掩码的位图。
pub fn bmp(mut dib:Vec<u8>) -> std::result::Result<Vec<u8>,String> {
    if dib.len()<40 || dib.len()>super::MAX_BYTES { return Err("剪贴板位图大小异常".into()) }
    let u32_at=|i|u32::from_le_bytes(dib[i..i+4].try_into().unwrap()) as usize;
    let header=u32_at(0);
    let compression=u32_at(16);
    let bits=u16::from_le_bytes([dib[14],dib[15]]);
    if !(40..=124).contains(&header) || !matches!(compression,0|3) || !matches!(bits,1|4|8|16|24|32) {
        return Err("不支持这种剪贴板位图，请改用 PNG 文件".into())
    }
    let colors=match u32_at(32) { 0 if bits<=8 => 1<<bits, n=>n };
    let offset=header+colors*4+if header==40 && compression==3 { 12 } else { 0 };
    if offset>=dib.len() { return Err("剪贴板位图缺少像素".into()) }
    let size=dib.len()+14;
    let mut data=Vec::with_capacity(size);
    data.extend_from_slice(b"BM");
    data.extend_from_slice(&(size as u32).to_le_bytes());
    data.extend_from_slice(&[0;4]);
    data.extend_from_slice(&((offset+14) as u32).to_le_bytes());
    data.append(&mut dib);
    Ok(data)
}

fn png(factory:&IWICImagingFactory,frame:&IWICBitmapFrameDecode,w:u32,h:u32) -> Result<Vec<u8>> {
    unsafe {
        let stream=SHCreateMemStream(None).ok_or_else(windows::core::Error::from_thread)?;
        let encoder=factory.CreateEncoder(&GUID_ContainerFormatPng,null())?;
        encoder.Initialize(&stream,WICBitmapEncoderNoCache)?;
        let mut target=None;
        encoder.CreateNewFrame(&mut target,std::ptr::null_mut())?;
        let target=target.ok_or_else(windows::core::Error::from_thread)?;
        target.Initialize(None)?;
        target.SetSize(w,h)?;
        let mut fmt=GUID_WICPixelFormat32bppBGRA;
        target.SetPixelFormat(&mut fmt)?;
        target.WriteSource(frame,null())?;
        target.Commit()?;
        encoder.Commit()?;
        let mut len=0;
        stream.Seek(0,STREAM_SEEK_END,Some(&mut len))?;
        if len==0 || len>super::MAX_BYTES as u64 { return Err(windows::core::Error::from(E_INVALIDARG)) }
        stream.Seek(0,STREAM_SEEK_SET,None)?;
        let mut data=vec![0;len as usize];
        let mut read=0;
        stream.Read(data.as_mut_ptr().cast(),len as u32,Some(&mut read)).ok()?;
        if read!=len as u32 { return Err(windows::core::Error::from(E_FAIL)) }
        Ok(data)
    }
}

fn decode(data:&[u8]) -> Result<Picture> {
    unsafe {
        let factory:IWICImagingFactory=CoCreateInstance(&CLSID_WICImagingFactory,None,CLSCTX_INPROC_SERVER)?;
        let stream=SHCreateMemStream(Some(data)).ok_or_else(windows::core::Error::from_thread)?;
        let decoder=factory.CreateDecoderFromStream(&stream,null(),WICDecodeMetadataCacheOnDemand)?;
        if decoder.GetFrameCount()?!=1 { return Err(windows::core::Error::from(E_INVALIDARG)) }
        let frame=decoder.GetFrame(0)?;
        let (mut w,mut h)=(0,0);
        frame.GetSize(&mut w,&mut h)?;
        if w==0 || h==0 || u64::from(w)*u64::from(h)>32*1024*1024 { return Err(windows::core::Error::from(E_INVALIDARG)) }
        let ratio=(1280./w.max(h) as f64).min(1.);
        let width=((w as f64*ratio).round() as u32).max(1);
        let height=((h as f64*ratio).round() as u32).max(1);
        let source:IWICBitmapSource=if ratio<1. {
            let scaler=factory.CreateBitmapScaler()?;
            scaler.Initialize(&frame,width,height,WICBitmapInterpolationModeFant)?;
            scaler.cast()?
        } else { frame.cast()? };
        let converted=WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA,&source)?;
        let mut pixels=vec![0; (width*height*4) as usize];
        converted.CopyPixels(null(),width*4,&mut pixels)?;
        let encoded;
        let (mime,bytes)=match decoder.GetContainerFormat()? {
            id if id==GUID_ContainerFormatPng => ("png",data),
            id if id==GUID_ContainerFormatJpeg => ("jpeg",data),
            _ => { encoded=png(&factory,&frame,w,h)?; ("png",encoded.as_slice()) }
        };
        let mut url=format!("data:image/{mime};base64,").into_bytes();
        let start=url.len();
        let mut count=(bytes.len().div_ceil(3)*4+1) as u32;
        url.resize(start+count as usize,0);
        CryptBinaryToStringA(bytes,windows::Win32::Security::Cryptography::CRYPT_STRING(CRYPT_STRING_BASE64.0|CRYPT_STRING_NOCRLF),Some(PSTR(url[start..].as_mut_ptr())),&mut count).ok()?;
        while url.last()==Some(&0) { url.pop(); }
        let url=String::from_utf8(url).map_err(|_|windows::core::Error::from(E_FAIL))?;
        Ok(Picture { url:url.into(),pixels,width,height,original:(w,h) })
    }
}

pub fn load(data:&[u8]) -> std::result::Result<Picture,String> {
    unsafe {
        CoInitializeEx(None,COINIT_MULTITHREADED).ok().map_err(|_|"无法启动图片解码器")?;
        let result=decode(data);
        CoUninitialize();
        result.map_err(|_|"图片无法解码，请使用不超过 3200 万像素的静态图片".into())
    }
}
