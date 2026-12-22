//! 24 格原图。折线用圆头，闭环首尾同点。圆的正半径画轮廓，负半径画实心点。
use super::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows_numerics::Vector2;

type Symbol=(&'static str,&'static [&'static [(u8,u8)]],&'static [(u8,u8,i8)]);
const SYMBOLS:&[Symbol]=&[
    ("focus",&[&[(12,1),(12,7)],&[(12,17),(12,23)],&[(1,12),(7,12)],&[(17,12),(23,12)]],&[(12,12,8),(12,12,-2)]),
    ("paw",&[&[(4,18),(5,15),(9,11),(12,10),(15,11),(19,15),(20,18),(19,20),(16,21),(12,20),(8,21),(5,20),(4,18)]],&[(4,10,-2),(9,5,-2),(15,5,-2),(20,10,-2)]),
    ("shield",&[&[(12,2),(21,5),(20,13),(18,17),(12,22),(6,17),(4,13),(3,5),(12,2)],&[(14,7),(10,12),(14,12),(11,16)]],&[]),
    ("chat",&[&[(6,3),(18,3),(21,5),(22,8),(22,14),(20,17),(17,18),(12,18),(6,22),(6,18),(3,16),(2,13),(2,8),(3,5),(6,3)],&[(7,9),(17,9)],&[(7,13),(13,13)]],&[]),
    ("bolt",&[&[(14,2),(4,14),(11,14),(10,22),(20,10),(13,10),(14,2)]],&[]),
    ("code",&[&[(7,6),(1,12),(7,18)],&[(17,6),(23,12),(17,18)],&[(14,3),(10,21)]],&[]),
    ("layers",&[&[(2,7),(12,2),(22,7),(12,12),(2,7)],&[(2,12),(12,17),(22,12)],&[(2,17),(12,22),(22,17)]],&[]),
    ("desktop",&[&[(3,4),(21,4),(22,5),(22,16),(2,16),(2,5),(3,4)],&[(12,16),(12,21)],&[(7,21),(17,21)]],&[]),
    ("archive",&[&[(2,4),(22,4),(22,9),(2,9),(2,4)],&[(4,9),(4,20),(20,20),(20,9)],&[(10,13),(14,13)]],&[]),
    ("cards",&[&[(7,5),(18,2),(22,17),(19,18)],&[(3,7),(16,7),(16,22),(3,22),(3,7)],&[(9,11),(12,14),(9,17),(6,14),(9,11)]],&[]),
    ("branch",&[&[(6,7),(6,17)],&[(6,13),(11,13),(17,7)]],&[(6,5,2),(6,19,2),(18,5,2)]),
    ("fish",&[&[(2,12),(6,7),(10,6),(14,8),(17,12),(22,7),(22,17),(17,12),(14,16),(10,18),(6,17),(2,12)],&[(9,7),(12,3),(15,8)]],&[(7,11,-1)]),
    ("inspect",&[&[(14,14),(21,21)],&[(6,10),(9,13),(14,7)]],&[(10,10,8)]),
    ("checklist",&[&[(14,3),(4,3),(4,21),(15,21)],&[(14,3),(20,9),(14,9),(14,3)],&[(8,12),(11,12)],&[(9,16),(13,19),(21,12)]],&[]),
    ("nodes",&[&[(7,6),(12,6),(12,18),(17,18)],&[(12,12),(17,12)],&[(2,4),(7,4),(7,9),(2,9),(2,4)],&[(17,9),(22,9),(22,14),(17,14),(17,9)],&[(17,16),(22,16),(22,21),(17,21),(17,16)]],&[]),
    ("cube",&[&[(12,2),(21,7),(21,17),(12,22),(3,17),(3,7),(12,2)],&[(3,7),(12,12),(21,7)],&[(12,12),(12,22)]],&[]),
    ("flag",&[&[(5,22),(5,3),(12,3),(14,5),(21,5),(19,9),(21,14),(14,14),(12,12),(5,12)]],&[]),
    ("maps",&[&[(2,6),(9,3),(15,6),(22,3),(22,18),(15,21),(9,18),(2,21),(2,6)],&[(9,3),(9,18)],&[(15,6),(15,21)]],&[]),
    ("grid",&[&[(3,4),(21,4),(21,20),(3,20),(3,4)],&[(3,9),(21,9)],&[(3,14),(21,14)],&[(10,9),(10,20)]],&[]),
    ("mail",&[&[(2,5),(22,5),(22,19),(2,19),(2,5)],&[(2,6),(12,14),(22,6)]],&[]),
    ("sun",&[&[(12,2),(12,6)],&[(12,18),(12,22)],&[(2,12),(6,12)],&[(18,12),(22,12)],&[(5,5),(8,8)],&[(16,16),(19,19)],&[(5,19),(8,16)],&[(16,8),(19,5)]],&[(12,12,3)]),
    ("leaf",&[&[(5,19),(3,15),(4,10),(8,6),(14,5),(21,2),(20,12),(17,17),(12,20),(5,19)],&[(3,22),(15,10)]],&[]),
    ("key",&[&[(12,8),(21,8),(21,13),(18,13),(18,11),(15,11),(15,14),(12,14)]],&[(7,11,5),(6,11,-1)]),
    ("clock",&[&[(12,6),(12,12),(16,14)]],&[(12,12,9)]),
    ("network",&[&[(2,12),(6,12),(9,5),(13,19),(16,12),(22,12)],&[(5,6),(8,3),(13,2),(18,4),(21,8)],&[(3,16),(6,20),(11,22),(16,21),(19,18)]],&[]),
    ("gate",&[&[(3,21),(3,10),(5,6),(9,3),(15,3),(19,6),(21,10),(21,21),(16,21),(16,12),(14,9),(10,9),(8,12),(8,21),(3,21)],&[(12,3),(12,8)],&[(3,13),(8,13)],&[(16,13),(21,13)]],&[]),
    ("book",&[&[(12,6),(7,4),(2,4),(2,19),(7,19),(12,21),(17,19),(22,19),(22,4),(17,4),(12,6),(12,21)]],&[]),
    ("moon",&[&[(12,3),(8,7),(8,12),(11,16),(16,17),(21,15),(18,20),(13,22),(7,21),(3,17),(2,12),(4,7),(8,4),(12,3)]],&[(18,7,3)]),
];

const FILES:&[Symbol]=&[
    ("folder",&[&[(2,5),(9,5),(12,8),(22,8),(22,20),(2,20),(2,5)]],&[]),
    ("config",&[&[(9,3),(6,4),(6,10),(3,12),(6,14),(6,20),(9,21)],&[(15,3),(18,4),(18,10),(21,12),(18,14),(18,20),(15,21)]],&[]),
    ("image",&[&[(2,4),(22,4),(22,20),(2,20),(2,4)],&[(2,17),(8,11),(13,16),(17,12),(22,17)]],&[(16,8,-2)]),
    ("document",&[&[(5,2),(14,2),(20,8),(20,22),(5,22),(5,2)],&[(14,2),(14,8),(20,8)],&[(9,13),(16,13)],&[(9,17),(14,17)]],&[]),
    ("open",&[&[(14,3),(21,3),(21,10)],&[(21,3),(10,14)],&[(10,5),(4,5),(4,20),(19,20),(19,14)]],&[]),
    ("copy",&[&[(8,8),(21,8),(21,21),(8,21),(8,8)],&[(4,16),(3,16),(3,3),(16,3),(16,4)]],&[]),
    ("stage",&[&[(4,12),(20,12)],&[(12,4),(12,20)]],&[]),
    ("unstage",&[&[(4,12),(20,12)]],&[]),
];

#[derive(Default)]
struct Cache {
    device:Option<ID2D1Device>,
    scale:f32,
    images:HashMap<(&'static str,u32),ID2D1Bitmap>,
}

thread_local! { static CACHE:RefCell<Cache>=RefCell::new(Cache::default()); }

// 进程退出时线程池可能已销毁。趁绘图设备还在主线程上，先释放 WARP 位图。
pub(in crate::window::workspace::sidebar) fn release() { drop(CACHE.take()); }

#[test]
fn shutdown_releases_warp_bitmaps_before_process_exit() {
    let gfx=crate::window::App::device().unwrap();
    unsafe {
        let props=D2D1_BITMAP_PROPERTIES1 {
            pixelFormat:D2D1_PIXEL_FORMAT { format:windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,alphaMode:D2D1_ALPHA_MODE_PREMULTIPLIED },
            bitmapOptions:D2D1_BITMAP_OPTIONS_TARGET,dpiX:96.,dpiY:96.,..Default::default()
        };
        let target=gfx.dc.CreateBitmap(D2D_SIZE_U {width:24,height:24},None,0,&props).unwrap();
        gfx.dc.SetTarget(&target);
    }
    let image=render(&gfx.dc,SYMBOLS[0],PAL.text).unwrap();
    CACHE.with_borrow_mut(|cache|{
        cache.device=Some(unsafe { gfx.dc.GetDevice().unwrap() });
        cache.images.insert(("focus",PAL.text),image);
    });
    super::super::shutdown();
    CACHE.with_borrow(|cache|assert!(cache.images.is_empty() && cache.device.is_none()));
}

pub(in crate::window::workspace::sidebar) fn choices()->impl Iterator<Item=(&'static str,&'static str)> {
    let labels=["焦点","爪印","盾牌","对话","闪电","代码","图层","桌面","归档","卡片","分支","小鱼","查找","清单","节点","方块","旗帜","地图","网格","邮件","太阳","叶子","钥匙","时钟","网络","大门","书本","月亮"];
    assert_eq!(labels.len(),SYMBOLS.len());
    SYMBOLS.iter().map(|s|s.0).zip(labels)
}

fn render(dc:&ID2D1DeviceContext,(_,lines,circles):Symbol,tone:u32)->Result<ID2D1Bitmap> {
    let point=|(x,y):(u8,u8)|Vector2 { X:x as f32,Y:y as f32 };
    unsafe {
        let factory=dc.GetFactory()?;
        let path=factory.CreatePathGeometry()?;
        let sink=path.Open()?;
        for &line in lines {
            let (&first,rest)=line.split_first().unwrap();
            sink.BeginFigure(point(first),D2D1_FIGURE_BEGIN_HOLLOW);
            for &v in rest { sink.AddLine(point(v)); }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        let props=D2D1_STROKE_STYLE_PROPERTIES {
            startCap:D2D1_CAP_STYLE_ROUND,endCap:D2D1_CAP_STYLE_ROUND,lineJoin:D2D1_LINE_JOIN_ROUND,..Default::default()
        };
        let style=factory.CreateStrokeStyle(&props,None)?;
        let size=D2D_SIZE_F { width:24.,height:24. };
        let rt=dc.CreateCompatibleRenderTarget(Some(&size),None,None,D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE)?;
        let brush=rt.CreateSolidColorBrush(&color(tone),None)?;
        rt.BeginDraw();
        rt.Clear(None);
        rt.DrawGeometry(&path,&brush,2.,&style);
        for &(x,y,r) in circles {
            let radius=r.unsigned_abs() as f32;
            let ellipse=D2D1_ELLIPSE { point:point((x,y)),radiusX:radius,radiusY:radius };
            if r<0 { rt.FillEllipse(&ellipse,&brush); }
            else { rt.DrawEllipse(&ellipse,&brush,2.,None); }
        }
        rt.EndDraw(None,None)?;
        rt.GetBitmap()
    }
}

pub(in crate::window::workspace::sidebar) fn draw(p:&Paint,name:&str,tone:u32,x:f32,center:f32,scale:f32)->bool {
    bitmap(p,name,tone,x,center,scale,24.)
}

/// 菜单行内的图标缩到 17px，和文字之间留出空隙。
pub(in crate::window::workspace::sidebar) fn menu_icon(p:&Paint,name:&str,tone:u32,x:f32,center:f32,scale:f32)->bool {
    bitmap(p,name,tone,x,center,scale,17.)
}

pub(in crate::window::workspace) fn file_icon(p:&Paint,name:&str,tone:u32,x:f32,center:f32,scale:f32) {
    bitmap(p,name,tone,x,center,scale,14.);
}

fn bitmap(p:&Paint,name:&str,tone:u32,x:f32,center:f32,scale:f32,size:f32)->bool {
    let Some(&symbol)=SYMBOLS.iter().chain(FILES).find(|s|s.0==name) else { return false };
    let dc=&p.gfx.dc;
    let Ok(device)=(unsafe { dc.GetDevice() }) else { return false };
    CACHE.with_borrow_mut(|cache| {
        if cache.device.as_ref()!=Some(&device) || cache.scale!=scale {
            *cache=Cache { device:Some(device),scale,..Default::default() };
        }
        let image=match cache.images.entry((symbol.0,tone)) {
            std::collections::hash_map::Entry::Occupied(e)=>e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e)=>{
                let Ok(bitmap)=render(dc,symbol,tone) else { return false };
                e.insert(bitmap)
            }
        };
        let snap=|v:f32|(v*scale).round()/scale;
        let area=rect(snap(x),snap(center-size/2.),size,size);
        unsafe { dc.DrawBitmap(&*image,Some(&area),1.,D2D1_INTERPOLATION_MODE_LINEAR,None,None); }
        true
    })
}
