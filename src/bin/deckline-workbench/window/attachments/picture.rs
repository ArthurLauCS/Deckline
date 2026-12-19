//! 新附件在后台读入，已保存的图片在进入视口时解码。剪贴板位图在内存中转 PNG。
use super::super::*;
use std::{ptr::null,sync::{Arc,Weak,OnceLock}};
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
        if self.pixels.is_empty() {
            let pic=restore(self.url.clone(),1280).ok_or_else(||windows::core::Error::from(E_INVALIDARG))?;
            if pic.original!=self.original { return Err(windows::core::Error::from(E_INVALIDARG)) }
            return pic.bitmap(gfx)
        }
        let props=D2D1_BITMAP_PROPERTIES1 {
            pixelFormat:D2D1_PIXEL_FORMAT { format:DXGI_FORMAT_B8G8R8A8_UNORM,alphaMode:D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX:96.,dpiY:96.,..Default::default()
        };
        unsafe { gfx.dc.CreateBitmap(D2D_SIZE_U { width:self.width,height:self.height },Some(self.pixels.as_ptr().cast()),self.width*4,&props) }
    }
}

// CF_DIB 没有 BMP 的文件头。这里只接收未压缩的常用桌面位图或带颜色掩码的位图。
pub fn bmp(mut dib:Vec<u8>) -> std::result::Result<Vec<u8>,String> {
    if dib.len()<40 || dib.len()>super::MAX_BYTES { return Err(crate::language::tr("剪贴板位图大小异常","Invalid clipboard bitmap size").into()) }
    let u32_at=|i|u32::from_le_bytes(dib[i..i+4].try_into().unwrap()) as usize;
    let header=u32_at(0);
    let compression=u32_at(16);
    let bits=u16::from_le_bytes([dib[14],dib[15]]);
    if !(40..=124).contains(&header) || !matches!(compression,0|3) || !matches!(bits,1|4|8|16|24|32) {
        return Err(crate::language::tr("不支持这种剪贴板位图，请改用 PNG 文件","Unsupported bitmap. Try a PNG file.").into())
    }
    let colors=match u32_at(32) { 0 if bits<=8 => 1<<bits, n=>n };
    let offset=header+colors*4+if header==40 && compression==3 { 12 } else { 0 };
    if offset>=dib.len() { return Err(crate::language::tr("剪贴板位图缺少像素","Missing bitmap pixels").into()) }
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

fn dimensions(w:u32,h:u32,edge:u32)->Option<(u32,u32)> {
    if w==0 || h==0 || u64::from(w)*u64::from(h)>32*1024*1024 { return None }
    let ratio=(edge as f64/w.max(h) as f64).min(1.);
    Some((((w as f64*ratio).round() as u32).max(1),((h as f64*ratio).round() as u32).max(1)))
}

pub(super) fn saved(url:&str,w:u32,h:u32)->Option<Picture> {
    if !url.starts_with("data:image/png;base64,") && !url.starts_with("data:image/jpeg;base64,") { return None }
    let (width,height)=dimensions(w,h,1280)?;
    Some(Picture { url:url.into(),pixels:Vec::new(),width,height,original:(w,h) })
}

fn decode(data:&[u8],saved:Option<Arc<str>>,edge:u32) -> Result<Picture> {
    unsafe {
        let factory:IWICImagingFactory=CoCreateInstance(&CLSID_WICImagingFactory,None,CLSCTX_INPROC_SERVER)?;
        let stream=SHCreateMemStream(Some(data)).ok_or_else(windows::core::Error::from_thread)?;
        let decoder=factory.CreateDecoderFromStream(&stream,null(),WICDecodeMetadataCacheOnDemand)?;
        if decoder.GetFrameCount()?!=1 { return Err(windows::core::Error::from(E_INVALIDARG)) }
        let frame=decoder.GetFrame(0)?;
        let (mut w,mut h)=(0,0);
        frame.GetSize(&mut w,&mut h)?;
        let (width,height)=dimensions(w,h,edge).ok_or_else(||windows::core::Error::from(E_INVALIDARG))?;
        let source:IWICBitmapSource=if width<w || height<h {
            let scaler=factory.CreateBitmapScaler()?;
            scaler.Initialize(&frame,width,height,WICBitmapInterpolationModeFant)?;
            scaler.cast()?
        } else { frame.cast()? };
        let converted=WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA,&source)?;
        let mut pixels=vec![0; (width*height*4) as usize];
        converted.CopyPixels(null(),width*4,&mut pixels)?;
        if let Some(url)=saved {
            let container=decoder.GetContainerFormat()?;
            if !((container==GUID_ContainerFormatPng && url.starts_with("data:image/png;base64,")) ||
                (container==GUID_ContainerFormatJpeg && url.starts_with("data:image/jpeg;base64,"))) { return Err(E_INVALIDARG.into()) }
            return Ok(Picture { url,pixels,width,height,original:(w,h) })
        }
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

fn restore(url:Arc<str>,edge:u32)->Option<Picture> {
    use windows::Win32::Security::Cryptography::CryptStringToBinaryA;
    if url.len()>super::MAX_BYTES { return None }
    let data=url.split_once(";base64,")?.1.as_bytes();
    if data.is_empty() || data.len()%4!=0 || !data.iter().all(|b|b.is_ascii_alphanumeric() || matches!(*b,b'/'|b'+'|b'=')) { return None }
    let mut bytes=vec![0;data.len()];
    let mut len=u32::try_from(bytes.len()).ok()?;
    unsafe { CryptStringToBinaryA(data,CRYPT_STRING_BASE64,Some(bytes.as_mut_ptr()),&mut len,None,None).ok()?; }
    let raw=&bytes[..len as usize];
    if !raw.starts_with(b"\x89PNG\r\n\x1a\n") && !raw.starts_with(&[255,216,255]) { return None }
    decode(raw,Some(url),edge).ok()
}

// 共享一个 WIC 线程，限制同时展开的图片数量。离开视口后，排队任务只留弱引用。
struct Job {
    window:usize,
    url:Weak<str>,
    active:Weak<()>,
    edge:u32,
    done:mpsc::Sender<Option<Picture>>,
}

pub(crate) enum Preview {
    Waiting { result:Receiver<Option<Picture>>, _active:Arc<()> },
    Ready(ID2D1Bitmap1),
    Failed,
}

impl Preview {
    pub fn start(url:&Arc<str>,window:usize,edge:u32)->Self {
        static QUEUE:OnceLock<mpsc::Sender<Job>>=OnceLock::new();
        let queue=QUEUE.get_or_init(||{
            let (tx,rx)=mpsc::channel::<Job>();
            let _=std::thread::Builder::new().name("image-preview".into()).spawn(move || {
                if unsafe { CoInitializeEx(None,COINIT_MULTITHREADED) }.is_err() { return }
                for job in rx {
                    if job.active.strong_count()==0 { continue }
                    let image=job.url.upgrade().and_then(|url|restore(url,job.edge));
                    if job.done.send(image).is_ok() && job.window!=0 && job.active.strong_count()!=0 {
                        unsafe { let _=InvalidateRect(Some(HWND(job.window as _)),None,false); }
                    }
                }
                unsafe { CoUninitialize(); }
            });
            tx
        });
        let (done,result)=mpsc::channel();
        let active=Arc::new(());
        let job=Job { window,url:Arc::downgrade(url),active:Arc::downgrade(&active),edge,done };
        if queue.send(job).is_err() { return Self::Failed }
        Self::Waiting { result,_active:active }
    }

    // Direct2D 设备归窗口线程，只在像素准备好之后上传一次。
    pub fn poll(&mut self,gfx:&Gfx) {
        if let Self::Waiting { result,.. }=self {
            *self=match result.try_recv() {
                Ok(Some(pic))=>pic.bitmap(gfx).map_or(Self::Failed,Self::Ready),
                Err(mpsc::TryRecvError::Empty)=>return,
                _=>Self::Failed,
            };
        }
    }

    pub fn status(&self)->&'static str {
        match self { Self::Waiting {..}=>crate::language::tr("正在加载图片…","Loading image…"),Self::Failed=>crate::language::tr("图片损坏或格式不支持","Damaged or unsupported image"),Self::Ready(_)=>"" }
    }
}

pub(crate) fn draw(p:&Paint,bitmap:&ID2D1Bitmap1,x:f32,y:f32,w:f32,h:f32,center:bool)->D2D_RECT_F {
    let size=unsafe { bitmap.GetSize() };
    let scale=(w.max(1.)/size.width).min(h.max(1.)/size.height).min(1.);
    let (bw,bh)=(size.width*scale,size.height*scale);
    let bounds=rect(if center { x+(w-bw)/2. } else { x },y+(h-bh)/2.,bw,bh);
    unsafe { p.gfx.dc.DrawBitmap(bitmap,Some(&bounds),1.,D2D1_INTERPOLATION_MODE_LINEAR,None,None); }
    bounds
}

pub fn load(data:&[u8]) -> std::result::Result<Picture,String> {
    unsafe {
        CoInitializeEx(None,COINIT_MULTITHREADED).ok().map_err(|_|crate::language::tr("无法启动图片解码器","Cannot start image decoder"))?;
        let result=decode(data,None,1280);
        CoUninitialize();
        result.map_err(|_|crate::language::tr("图片无法解码，请使用不超过 3200 万像素的静态图片","Cannot decode. Use a still image up to 32 MP.").into())
    }
}
