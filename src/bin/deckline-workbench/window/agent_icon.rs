//! 标签上的模型图标。颜色只说是哪一家，不随状态变；在做事时图标自己动，要用户处理的事看右上角的小标。
//! 每种样子按缩放画一次存成位图，之后直接贴上去，不在每帧重新画路径。
use super::*;
use std::{cell::RefCell,collections::HashMap};
use windows::Win32::Graphics::{Direct2D::Common::*,Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM};
use windows_numerics::{Matrix3x2,Vector2};
use workspace::Change;

const SIZE:f32=16.;
/// 连同小标和跳动余量在内，整块位图的边长。
pub(super) const SPAN:f32=30.;
const FRAMES:u64=12;
/// 跳一下最多放大多少，分几档画。
const GROW:f32=0.18;
const STEPS:f32=8.;
/// Claude 星芒每根射线的角度和长短，略有出入才像手画的。
const RAYS:[(f32,f32);12]=[(-90.,10.6),(-61.,10.2),(-33.,10.8),(-5.,10.),(24.,10.6),(52.,10.),(83.,10.8),(112.,10.2),(141.,10.6),(169.,10.),(199.,10.8),(232.,10.2)];

#[derive(Clone,Copy,PartialEq,Eq,Hash,Debug)]
enum Badge { Ask,Fail,New,Work,Draft }

impl Badge {
    /// 和侧栏里这个状态的字同色。
    fn tone(self)->u32 { match self { Self::Ask=>PAL.gold,Self::Fail=>PAL.neg,Self::New=>PAL.pos,Self::Work|Self::Draft=>PAL.link } }
}

#[derive(Clone,Copy,PartialEq,Eq,Hash,Debug,Default)]
pub(super) struct Look { badge:Option<Badge>,frame:Option<u8>,grow:u8,faded:bool }

impl Look {
    /// `beat` 是动效时钟，动效关闭时为空，运行中改用不动的蓝点表示。
    pub(super) fn of(state:Change,beat:Option<u64>)->Self {
        let badge=match state {
            Change::Running if beat.is_none()=>Some(Badge::Work),
            Change::Partial|Change::Interrupted=>Some(Badge::Ask),
            Change::Session("有草稿")=>Some(Badge::Draft),
            Change::Session("已排队")=>Some(Badge::Work),
            _=>match state.priority() { 0=>Some(Badge::Ask),1=>Some(Badge::Fail),2=>Some(Badge::New),_=>None },
        };
        let frame=beat.filter(|_|state==Change::Running).map(|n|(n%FRAMES) as u8);
        Self { badge,frame,grow:0,faded:state==Change::Session("已休眠") }
    }
    pub(super) fn moving(self)->bool { self.frame.is_some() }
    /// 新消息刚到时跳一下，`wave` 从 0 到 1。
    pub(super) fn bounce(self,wave:f32)->Self { Self { grow:(wave.clamp(0.,1.)*STEPS).round() as u8,..self } }
}

#[derive(Default)]
struct Cache {
    device:Option<ID2D1Device>,
    bg:u32,
    images:HashMap<(u32,usize,Look),ID2D1Bitmap1>,
}

thread_local! { static CACHE:RefCell<Cache>=RefCell::new(Cache::default()); }

// 进程退出时线程池可能已销毁。趁绘图设备还在主线程上，先释放 WARP 位图。
pub(super) fn release() { drop(CACHE.take()); }

/// 以 (x,y) 为中心画一个图标。
pub(super) fn draw(p:&Paint,agent:Agent,look:Look,x:f32,y:f32,scale:f32) {
    let dc=&p.gfx.dc;
    let Ok(device)=(unsafe { dc.GetDevice() }) else { return };
    CACHE.with_borrow_mut(|cache| {
        // 换主题、换设备时重画；两个窗口在不同缩放的屏幕上时各存一份。
        if cache.device.as_ref()!=Some(&device) || cache.bg!=PAL.bg || cache.images.len()>256 {
            *cache=Cache { device:Some(device.clone()),bg:PAL.bg,..Default::default() };
        }
        let image=match cache.images.entry((scale.to_bits(),agent as usize,Look { faded:false,..look })) {
            std::collections::hash_map::Entry::Occupied(e)=>e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e)=>{
                let Ok(image)=render(&device,agent,look,scale) else { return };
                e.insert(image)
            }
        };
        let side=(SPAN*scale).ceil()/scale;
        let y=y+2.*p.depression(rect(x-SIZE*0.5,y-SIZE*0.5,SIZE,SIZE));
        let snap=|v:f32|((v-side*0.5)*scale).round()/scale;
        // 休眠时整张一起变淡，线条重叠的地方不会发亮。
        unsafe { dc.DrawBitmap(&*image,Some(&rect(snap(x),snap(y),side,side)),if look.faded { 0.42 } else { 1. },D2D1_INTERPOLATION_MODE_LINEAR,None,None); }
    })
}

fn render(device:&ID2D1Device,agent:Agent,look:Look,scale:f32)->Result<ID2D1Bitmap1> {
    let pixels=(SPAN*scale).ceil();
    let half=pixels/scale*0.5;
    let at=|x:f32,y:f32|Vector2 { X:x,Y:y };
    unsafe {
        let dc=device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        dc.SetDpi(96.*scale,96.*scale);
        let props=D2D1_BITMAP_PROPERTIES1 {
            pixelFormat:D2D1_PIXEL_FORMAT { format:DXGI_FORMAT_B8G8R8A8_UNORM,alphaMode:D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX:96.*scale,dpiY:96.*scale,bitmapOptions:D2D1_BITMAP_OPTIONS_TARGET,..Default::default()
        };
        let image=dc.CreateBitmap(D2D_SIZE_U { width:pixels as u32,height:pixels as u32 },None,0,&props)?;
        let round=dc.GetFactory()?.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES {
            startCap:D2D1_CAP_STYLE_ROUND,endCap:D2D1_CAP_STYLE_ROUND,lineJoin:D2D1_LINE_JOIN_ROUND,..Default::default()
        },None)?;
        let ink=dc.CreateSolidColorBrush(&color(agent.tone()),None)?;
        let clear=dc.CreateSolidColorBrush(&D2D1_COLOR_F::default(),None)?;
        let disc=|x:f32,y:f32,r:f32,brush:&ID2D1SolidColorBrush|dc.FillEllipse(&D2D1_ELLIPSE { point:at(x,y),radiusX:r,radiusY:r },brush);
        // 把已经画上的部分擦成透明。
        let cut=|on:bool|dc.SetPrimitiveBlend(if on { D2D1_PRIMITIVE_BLEND_COPY } else { D2D1_PRIMITIVE_BLEND_SOURCE_OVER });
        dc.SetTarget(&image);
        dc.BeginDraw();
        dc.Clear(None);
        // 图标按 24 格画：先在格子里缩放和平移，再放到位图正中。
        let k=SIZE/24.*(1.+GROW*look.grow as f32/STEPS);
        let grid=|sx:f32,sy:f32,dx:f32,dy:f32|dc.SetTransform(&Matrix3x2 { M11:k*sx,M12:0.,M21:0.,M22:k*sy,M31:half+k*(dx-12.),M32:half+k*(dy-12.) });
        grid(1.,1.,0.,0.);
        let turn=look.frame.map(|f|f as f32/FRAMES as f32*std::f32::consts::TAU);
        match agent {
            // 一道长短波绕着星芒转。
            Agent::Claude=>for (i,(angle,length)) in RAYS.into_iter().enumerate() {
                let length=length*turn.map_or(1.,|t|0.73+0.27*(i as f32/12.*std::f32::consts::TAU-t).cos());
                let (sin,cos)=angle.to_radians().sin_cos();
                dc.DrawLine(at(12.+1.2*cos,12.+1.2*sin),at(12.+length*cos,12.+length*sin),&ink,2.3,&round);
            },
            // 六瓣云慢转，里面的光标一闪一闪。
            Agent::Codex=>{
                for i in 0..6 {
                    let (sin,cos)=(turn.unwrap_or(0.)/6.+(i as f32*60.-90.).to_radians()).sin_cos();
                    disc(12.+6.7*cos,12.+6.7*sin,4.5,&ink);
                }
                disc(12.,12.,7.4,&ink);
                cut(true);
                dc.DrawLine(at(7.6,8.4),at(10.6,12.),&clear,2.1,&round);
                dc.DrawLine(at(10.6,12.),at(7.6,15.6),&clear,2.1,&round);
                if look.frame.is_none_or(|f|f<7) { dc.DrawLine(at(13.,15.4),at(16.6,15.4),&clear,2.1,&round); }
                cut(false);
            }
            // 拱形浮起来拉长，落下时压扁，脚下留一道影子。
            Agent::Gemini=>{
                if let Some(t)=turn {
                    let lift=0.5-0.5*t.cos();
                    if lift>0.2 {
                        ink.SetOpacity(0.55);
                        dc.DrawLine(at(5.+4.*lift,23.2),at(19.-4.*lift,23.2),&ink,1.5,&round);
                        ink.SetOpacity(1.);
                    }
                    let (sx,sy)=(1.04-0.16*lift,0.84+0.16*lift);
                    grid(sx,sy,12.-12.*sx,21.4-3.4*lift-20.6*sy);
                } else { grid(1.,1.,0.,1.); }
                let path=dc.GetFactory()?.CreatePathGeometry()?;
                let sink=path.Open()?;
                sink.BeginFigure(at(1.9,20.2),D2D1_FIGURE_BEGIN_FILLED);
                for [a,b,c,d,e,f] in [[7.,18.4,6.6,2.6,12.,2.6],[17.4,2.6,17.,18.4,22.1,20.2],[17.4,21.6,16.2,13.4,12.,13.4],[7.8,13.4,6.6,21.6,1.9,20.2]] {
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1:at(a,b),point2:at(c,d),point3:at(e,f) });
                }
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                sink.Close()?;
                dc.FillGeometry(&path,&ink,None);
                dc.DrawGeometry(&path,&ink,0.9,&round);
            }
        }
        dc.SetTransform(&Matrix3x2::identity());
        if let Some(badge)=look.badge {
            let (x,y)=(half+SIZE*0.5-1.4,half-SIZE*0.5+1.8);
            // 先在图标上擦出一圈空隙，小标压在哪种颜色上都分得开。
            cut(true);
            disc(x,y,match badge { Badge::Ask=>5.4,Badge::Fail=>4.6,_=>4.2 },&clear);
            cut(false);
            let tone=dc.CreateSolidColorBrush(&color(badge.tone()),None)?;
            match badge {
                Badge::Ask=>{
                    disc(x,y,4.1,&tone);
                    let mark=dc.CreateSolidColorBrush(&color(PAL.bg),None)?;
                    dc.DrawLine(at(x,y-2.6),at(x,y+0.6),&mark,1.4,None);
                    dc.DrawLine(at(x,y+1.4),at(x,y+2.7),&mark,1.4,None);
                }
                Badge::Fail=>for s in [-2.2,2.2] { dc.DrawLine(at(x-2.2,y-s),at(x+2.2,y+s),&tone,1.7,&round); },
                Badge::New|Badge::Work=>disc(x,y,3.,&tone),
                Badge::Draft=>dc.DrawEllipse(&D2D1_ELLIPSE { point:at(x,y),radiusX:2.4,radiusY:2.4 },&tone,1.4,None),
            }
        }
        dc.EndDraw(None,None)?;
        dc.SetTarget(None);
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 预乘透明度的 BGRA 像素。
    fn pixels(gfx:&Gfx,image:&ID2D1Bitmap1)->Vec<[u8;4]> {
        unsafe {
            let size=image.GetPixelSize();
            let props=D2D1_BITMAP_PROPERTIES1 { pixelFormat:image.GetPixelFormat(),dpiX:96.,dpiY:96.,bitmapOptions:D2D1_BITMAP_OPTIONS_CPU_READ|D2D1_BITMAP_OPTIONS_CANNOT_DRAW,..Default::default() };
            let read=gfx.dc.CreateBitmap(size,None,0,&props).unwrap();
            read.CopyFromBitmap(None,image,None).unwrap();
            let map=read.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            let out=(0..size.height).flat_map(|y|std::slice::from_raw_parts(map.bits.add((y*map.pitch) as usize) as *const [u8;4],size.width as usize).to_vec()).collect();
            read.Unmap().unwrap();
            out
        }
    }

    fn icon(gfx:&Gfx,agent:Agent,look:Look)->Vec<[u8;4]> {
        pixels(gfx,&render(&unsafe { gfx.dc.GetDevice().unwrap() },agent,look,1.5).unwrap())
    }

    fn states()->[Change;17] {
        use Change::*;
        [Request(1,"等待确认"),RelayDecision,Asking,Denied,Failed,Closed,Partial,Interrupted,Unread,Running,Stopped,
            Session("有草稿"),Session("已排队"),Session("停止中"),Session("已休眠"),Session("当前"),Session("已打开")]
    }

    // 小标和侧栏里这个状态的字同色；不用处理的状态没有小标，也不动。
    #[test]
    fn badges_share_the_sidebar_colour_and_only_running_moves() {
        for state in states() {
            let look=Look::of(state,Some(7));
            assert_eq!(look.moving(),state==Change::Running,"{state:?}");
            let marked=state.priority()<5 && !matches!(state,Change::Running|Change::Session("停止中"));
            assert_eq!(look.badge.map(Badge::tone),marked.then(||state.label().1),"{state:?}");
            assert_eq!(look.faded,state==Change::Session("已休眠"));
        }
        // 动效关掉后运行中也不动，改用同色的小标。
        let still=Look::of(Change::Running,None);
        assert!(!still.moving() && still.badge.map(Badge::tone)==Some(Change::Running.label().1));
    }

    // 不管在做什么、跳不跳，图标只有这一家的颜色，小标只加在右上角。
    #[test]
    fn icons_keep_the_agent_colour_and_every_running_frame_differs() {
        let gfx=App::device().unwrap();
        for agent in Agent::ALL {
            let tone=agent.tone();
            let own=|all:&[[u8;4]]|all.iter().all(|&[b,g,r,a]|[(b,tone&255),(g,tone>>8&255),(r,tone>>16&255)].into_iter()
                .all(|(v,full)|(v as f32-full as f32*a as f32/255.).abs()<=2.5));
            let rest=icon(&gfx,agent,Look::of(Change::Session("当前"),Some(0)));
            assert!(own(&rest) && rest.iter().filter(|p|p[3]>200).count()>80,"{agent:?}");
            let frames=(0..FRAMES).map(|n|icon(&gfx,agent,Look::of(Change::Running,Some(n)))).collect::<Vec<_>>();
            for (n,frame) in frames.iter().enumerate() {
                assert!(own(frame),"{agent:?} 第 {n} 格");
                assert!(*frame!=frames[(n+1)%frames.len()],"{agent:?} 第 {n} 格和下一格一样");
            }
            assert!(own(&icon(&gfx,agent,Look::of(Change::Session("当前"),Some(0)).bounce(1.))));
            let side=(SPAN*1.5).ceil() as usize;
            for state in [Change::Asking,Change::Failed,Change::Unread,Change::Session("已排队"),Change::Session("有草稿")] {
                let marked=icon(&gfx,agent,Look::of(state,Some(0)));
                assert!(!own(&marked),"{agent:?} {state:?} 看不到小标");
                assert!((0..side*side).filter(|&i|marked[i]!=rest[i]).all(|i|i%side>side/2 && i/side<side/2),"{agent:?} {state:?} 小标越出右上角");
            }
        }
    }

    // 画过的样子留着直接贴；换主题重画，退出前放掉。
    #[test]
    fn icons_are_drawn_once_and_released_before_exit() {
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.switch(true);
        release();
        let count=||CACHE.with_borrow(|c|c.images.len());
        a.draw(hwnd).unwrap();
        assert_eq!(count(),1);
        a.draw(hwnd).unwrap();
        assert_eq!(count(),1);
        PAL.set(Theme::Paper);
        a.draw(hwnd).unwrap();
        assert_eq!((count(),CACHE.with_borrow(|c|c.bg)),(1,PAL.bg));
        PAL.set(Theme::Warm);
        release();
        assert!(CACHE.with_borrow(|c|c.images.is_empty() && c.device.is_none()));
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }
}
