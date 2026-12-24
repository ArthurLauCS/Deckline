//! 运行中的 100 毫秒脉冲与协作条脉冲只重画会动的位置。
//! 会动的位置在每帧绘制时如实记下：标签行、正文末尾的工作行、底部协作条与状态条、正文里运行中的子代理胶囊。
//! 脉冲只让这些位置失效；画的时候先用上一帧铺底，再把整帧绘制限制在失效区域内，呈现时也只交出这些区域。
//! 任何别处的失效都会并进同一块失效区域照常重画；区域覆盖整窗、尺寸或 DPI 变了、
//! 正在拖动分隔条或有翻页过渡时一律画整帧。
use windows::{core::{Interface,Result},Win32::{Foundation::*,Graphics::{Direct2D::{*,Common::*},Dxgi::{IDXGISwapChain1,DXGI_PRESENT,DXGI_PRESENT_PARAMETERS,Common::DXGI_FORMAT_B8G8R8A8_UNORM},Gdi::*}}};

#[derive(Default)]
pub(super) struct Pulse {
    /// 上一帧的整幅画面与 DPI。只在有会话运行或协作进行时保留，空闲时释放。
    pub(super) frame:Option<(ID2D1Bitmap1,f32)>,
    /// 最近一次失效是否来自脉冲。只有脉冲触发的这次绘制才走局部路径。
    pending:bool,
    /// WM_PAINT 取到的失效区域（像素）。
    pub(super) dirty:Option<Vec<RECT>>,
    /// 本帧会动的位置（DIP）。
    pub(super) areas:Vec<[f32;4]>,
    /// 其中按秒变化文字的位置。只跨秒、没有动效相位变化时只让这些位置失效。
    pub(super) seconds:Vec<[f32;4]>,
    #[cfg(test)]
    pub(super) partial_frames:usize,
    #[cfg(test)]
    pub(super) keep:bool,
    /// 测试用：脉冲让会动的位置失效的次数。
    #[cfg(test)]
    pub(super) pulses:usize,
    /// 测试用：其中只让按秒变化位置失效的次数。
    #[cfg(test)]
    pub(super) second_pulses:usize,
}

/// 窗口当前的失效区域，按矩形列出（像素）。须在 BeginPaint 之前取。
pub(super) fn update_rects(hwnd:HWND)->Vec<RECT> {
    unsafe {
        let rgn=CreateRectRgn(0,0,0,0);
        let mut out=Vec::new();
        if GetUpdateRgn(hwnd,rgn,false).0>1 {
            let n=GetRegionData(rgn,0,None);
            if n as usize>=size_of::<RGNDATAHEADER>() {
                let mut buf=vec![0u32;(n as usize).div_ceil(4)];
                if GetRegionData(rgn,n,Some(buf.as_mut_ptr().cast()))==n {
                    let head=&*(buf.as_ptr() as *const RGNDATAHEADER);
                    let start=(buf.as_ptr() as *const u8).add(head.dwSize as usize) as *const RECT;
                    out=std::slice::from_raw_parts(start,head.nCount as usize).to_vec();
                }
            }
        }
        let _=DeleteObject(rgn.into());
        out
    }
}

impl Pulse {
    /// 本次绘制是否只画脏区。返回 (DIP 剪裁区, 像素呈现区)；不满足条件时为 None，调用方画整帧。
    pub(super) fn take(&mut self,size:(u32,u32),buffer_width:u32,scale:f32,whole:bool)->Option<(Vec<D2D_RECT_F>,Vec<RECT>)> {
        let pending=std::mem::take(&mut self.pending);
        let dirty=self.dirty.take()?;
        if !pending || whole || buffer_width!=size.0 || self.frame.is_none() { return None }
        let clamp=|r:&RECT|RECT { left:r.left.max(0),top:r.top.max(0),right:r.right.min(size.0 as i32),bottom:r.bottom.min(size.1 as i32) };
        let rects=dirty.iter().map(clamp).filter(|r|r.right>r.left && r.bottom>r.top).collect::<Vec<_>>();
        let area:i64=rects.iter().map(|r|(r.right-r.left) as i64*(r.bottom-r.top) as i64).sum();
        if rects.is_empty() || area>=size.0 as i64*size.1 as i64 { return None }
        let clip=rects.iter().map(|r|D2D_RECT_F { left:r.left as f32/scale,top:r.top as f32/scale,right:r.right as f32/scale,bottom:r.bottom as f32/scale }).collect();
        Some((clip,rects))
    }

    /// 让会动的位置失效。还没画过、不知道位置时整窗失效。
    pub(super) fn invalidate(&mut self,hwnd:HWND,scale:f32) { self.invalidate_areas(hwnd,scale,false); }

    /// 只跨秒时只让按秒变化的位置失效，标签行等没变的位置不重画。
    pub(super) fn invalidate_seconds(&mut self,hwnd:HWND,scale:f32) { self.invalidate_areas(hwnd,scale,true); }

    fn invalidate_areas(&mut self,hwnd:HWND,scale:f32,seconds:bool) {
        #[cfg(test)]
        { self.pulses+=1; self.second_pulses+=usize::from(seconds); }
        let areas=if seconds && !self.areas.is_empty() { &self.seconds } else { &self.areas };
        unsafe {
            if self.areas.is_empty() { let _=InvalidateRect(Some(hwnd),None,false); return }
            for &[x,y,w,h] in areas {
                if w<=0. || h<=0. { continue }
                let r=RECT { left:(x*scale).floor() as i32-1,top:(y*scale).floor() as i32-1,right:((x+w)*scale).ceil() as i32+1,bottom:((y+h)*scale).ceil() as i32+1 };
                let _=InvalidateRect(Some(hwnd),Some(&r),false);
            }
        }
        self.pending=true;
    }

    /// 外部已自行让某块区域失效，仍按脉冲处理。
    pub(super) fn mark(&mut self) { self.pending=true; }
}

// 局部更新是工作台专用的绘制路径，独立监视器不需要编译或保留这组资源。
impl crate::gfx::Gfx {
    /// 局部重绘用：EndDraw 之后、呈现之前，把这一帧整幅存进 `last`。
    /// 下一帧只重画脏区时先用它铺底，脏区以外与上一帧逐像素一致。
    pub(super) fn keep_frame(&self, last: &mut Option<(ID2D1Bitmap1, f32)>) -> Result<()> {
        unsafe {
            let target: ID2D1Bitmap1 = self.dc.GetTarget()?.cast()?;
            let size = target.GetPixelSize();
            let (dpi, _) = { let (mut x, mut y) = (0., 0.); self.dc.GetDpi(&mut x, &mut y); (x, y) };
            if !last.as_ref().is_some_and(|(b, d)| b.GetPixelSize() == size && *d == dpi) {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                    dpiX: dpi,
                    dpiY: dpi,
                    ..Default::default()
                };
                *last = Some((self.dc.CreateBitmap(size, None, 0, &props)?, dpi));
            }
            last.as_ref().unwrap().0.CopyFromBitmap(None, &target, None)
        }
    }

    /// 记录绘制指令，刷新时只在各失效矩形内回放，避免在相距很远的区域之间创建大图层。
    pub(super) fn begin_dirty(&self, last:&Option<(ID2D1Bitmap1,f32)>) -> Result<Option<(ID2D1Bitmap1,ID2D1CommandList)>> {
        unsafe {
            let Some((frame,dpi))=last else { return Ok(None) };
            let target:ID2D1Bitmap1=self.dc.GetTarget()?.cast()?;
            let (mut x,mut y)=(0.,0.);
            self.dc.GetDpi(&mut x,&mut y);
            if frame.GetPixelSize()!=target.GetPixelSize() || *dpi!=x { return Ok(None) }
            target.CopyFromBitmap(None,frame,None)?;
            let list=self.dc.CreateCommandList()?;
            self.dc.SetTarget(&list);
            self.dc.BeginDraw();
            Ok(Some((target,list)))
        }
    }

    pub(super) fn end_dirty(&self, (target,list):(ID2D1Bitmap1,ID2D1CommandList), dirty:&[D2D_RECT_F]) -> Result<()> {
        unsafe {
            let ended=self.dc.EndDraw(None,None);
            self.dc.SetTarget(&target);
            ended?;
            list.Close()?;
            self.dc.BeginDraw();
            for r in dirty {
                self.dc.PushAxisAlignedClip(r,D2D1_ANTIALIAS_MODE_ALIASED);
                self.dc.DrawImage(&list,None,None,D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,D2D1_COMPOSITE_MODE_SOURCE_OVER);
                self.dc.PopAxisAlignedClip();
            }
            self.dc.EndDraw(None,None)
        }
    }

    /// 局部重绘的呈现：只把 `dirty`（像素）交给合成器更新，其余沿用上一帧。
    pub(super) fn present_dirty(&self, swap: &IDXGISwapChain1, dirty: &mut [RECT]) -> Result<()> {
        unsafe {
            self.dc.SetTarget(None);
            let params = DXGI_PRESENT_PARAMETERS { DirtyRectsCount: dirty.len() as u32, pDirtyRects: dirty.as_mut_ptr(), pScrollRect: std::ptr::null_mut(), pScrollOffset: std::ptr::null_mut() };
            swap.Present1(0, DXGI_PRESENT(0), &params).ok()
        }
    }
}

impl super::App {
    /// 脉冲：只重画会动的位置。
    pub(super) fn pulse_redraw(&mut self,hwnd:HWND) { self.pulse.invalidate(hwnd,self.scale); }

    /// 只跨秒：只重画秒数所在的位置。
    pub(super) fn second_redraw(&mut self,hwnd:HWND) { self.pulse.invalidate_seconds(hwnd,self.scale); }

    /// 是否需要保留上一帧：有会话在运行、协作进行中或标签图标在动，下一次脉冲才可能局部重画。
    pub(super) fn keeps_frame(&self)->bool {
        #[cfg(test)]
        if self.pulse.keep { return true }
        self.sessions.beat.get().is_some() || self.chat.relay.live() || std::iter::once(&self.chat).chain(&self.sessions.others).any(|c|c.busy && !c.awaiting())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{App,create};
    use windows::Win32::{Foundation::RECT,Graphics::Direct2D::{*,Common::*}};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

    fn pixels(a:&App)->(u32,u32,Vec<u32>) {
        let (frame,dpi)=a.pulse.frame.as_ref().unwrap();
        unsafe {
            let size=frame.GetPixelSize();
            let props=D2D1_BITMAP_PROPERTIES1 {
                pixelFormat:D2D1_PIXEL_FORMAT { format:DXGI_FORMAT_B8G8R8A8_UNORM,alphaMode:D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX:*dpi,dpiY:*dpi,bitmapOptions:D2D1_BITMAP_OPTIONS_CPU_READ|D2D1_BITMAP_OPTIONS_CANNOT_DRAW,..Default::default()
            };
            let read=a.gfx.dc.CreateBitmap(size,None,0,&props).unwrap();
            read.CopyFromBitmap(None,frame,None).unwrap();
            let map=read.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            let mut out=Vec::with_capacity((size.width*size.height) as usize);
            for y in 0..size.height {
                let row=std::slice::from_raw_parts(map.bits.add((y*map.pitch) as usize) as *const u32,size.width as usize);
                out.extend_from_slice(row);
            }
            read.Unmap().unwrap();
            (size.width,size.height,out)
        }
    }

    // 脉冲帧只改动失效区域：区域外与上一帧逐像素一致，区域内与随后的整帧逐像素一致；
    // 失效区域覆盖整窗、没有上一帧或不是脉冲触发时都画整帧。
    #[test]
    fn pulse_frames_repaint_only_the_moving_areas() {
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.size=(1100,760);
        a.switch(true);
        a.pulse.keep=true;
        a.reader.begin("提问","Codex");
        a.reader.append("第一段回复\n",true);
        a.chat.last_time="10:01".into();
        a.draw(hwnd).unwrap();
        assert!(!a.pulse.areas.is_empty(),"整帧记下会动的位置");
        let (w,h,before)=pixels(&a);
        let band=a.size.1 as i32-200;
        let dirty=RECT { left:0,top:band,right:w as i32,bottom:h as i32 };
        // 正文与状态条都变了，但只让底部一段失效。
        a.reader.append(&"新增正文行\n".repeat(30),true);
        a.chat.last_time="10:02".into();
        a.pulse.mark();
        a.pulse.dirty=Some(vec![dirty]);
        a.draw(hwnd).unwrap();
        assert_eq!(a.pulse.partial_frames,1);
        let (_,_,partial)=pixels(&a);
        let inside=|i:usize|(i/w as usize) as i32>=band;
        assert!((0..before.len()).filter(|&i|!inside(i)).all(|i|partial[i]==before[i]),"失效区域外沿用上一帧");
        assert!((0..before.len()).filter(|&i|inside(i)).any(|i|partial[i]!=before[i]),"失效区域内已重画");
        a.draw(hwnd).unwrap();
        assert_eq!(a.pulse.partial_frames,1,"非脉冲触发画整帧");
        let (_,_,full)=pixels(&a);
        assert!((0..full.len()).filter(|&i|inside(i)).all(|i|partial[i]==full[i]),"区域内与整帧一致");
        // 覆盖整窗的失效、未标记脉冲时都画整帧。
        a.pulse.mark();
        a.pulse.dirty=Some(vec![RECT { left:0,top:0,right:w as i32,bottom:h as i32 }]);
        a.draw(hwnd).unwrap();
        a.pulse.dirty=Some(vec![dirty]);
        a.draw(hwnd).unwrap();
        assert_eq!(a.pulse.partial_frames,1);
        // 空闲且不保留上一帧时释放，脉冲也只能画整帧。
        a.pulse.keep=false;
        a.draw(hwnd).unwrap();
        assert!(a.pulse.frame.is_none());
        a.pulse.mark();
        a.pulse.dirty=Some(vec![dirty]);
        a.draw(hwnd).unwrap();
        assert_eq!(a.pulse.partial_frames,1);
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }

    #[test]
    fn disjoint_dirty_rectangles_match_a_full_frame_without_touching_other_pixels() {
        use super::super::{motion,PAL,Theme};
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        let enabled=motion::enabled();
        motion::enable(false);
        a.switch(true);
        a.pulse.keep=true;
        a.reader=crate::reader::Reader::new(crate::history::History::demo(8));
        PAL.set(Theme::Ink);
        a.draw(hwnd).unwrap();
        let (w,h,before)=pixels(&a);
        let bands=[
            RECT {left:0,top:0,right:w as i32,bottom:28},
            RECT {left:77,top:88,right:(w as i32-110).max(120),bottom:193},
            RECT {left:8,top:h as i32-54,right:w as i32-8,bottom:h as i32-3},
        ];
        PAL.set(Theme::Paper);
        a.pulse.mark();
        a.pulse.dirty=Some(bands.to_vec());
        a.draw(hwnd).unwrap();
        assert_eq!(a.pulse.partial_frames,1);
        let (_,_,partial)=pixels(&a);
        a.draw(hwnd).unwrap();
        let (_,_,full)=pixels(&a);
        for (i,&p) in partial.iter().enumerate() {
            let (x,y)=((i%w as usize) as i32,(i/w as usize) as i32);
            let inside=bands.iter().any(|r|(r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y));
            assert_eq!(p,if inside { full[i] } else { before[i] },"坐标 {x},{y}，在更新区内 {inside}");
        }
        PAL.set(Theme::Warm);
        motion::enable(enabled);
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }

    #[test]
    #[ignore="单独用 release 量两个隐藏窗格、八条模拟会话的进程用时，不启动客户端"]
    fn multiple_chats_animation_cost() {
        use super::super::{motion,resources::Processes,workspace::FRONT};
        use std::time::{Duration,Instant};
        let mut panes=Vec::new();
        FRONT.set(Some(true));
        for _ in 0..2 {
            let hwnd=create().unwrap();
            let mut a=App::new(hwnd).unwrap();
            a.switch(true);
            for _ in 1..4 { assert!(a.create_slot()); }
            a.reader=crate::reader::Reader::new(crate::history::History::demo(80));
            a.reader.tail();
            panes.push(a);
        }
        let enabled=motion::enabled();
        for (label,active,waiting,animate) in [("动效",true,false,true),("静态",true,false,false),("等确认",true,true,true),("空闲",false,false,true)] {
            motion::enable(animate);
            let started=Instant::now()-Duration::from_secs(2);
            for a in &mut panes {
                for c in std::iter::once(&mut a.chat).chain(&mut a.sessions.others) {
                    c.busy=active;
                    c.started=active.then_some(started);
                    c.tasks=Default::default();
                    c.meter.begin_at(started);
                    c.work.begin(started);
                    if waiting { c.tasks.ask_relay(99,"待确认".into(),"请核对".into()); }
                }
                a.draw(a.hwnd).unwrap();
                a.pulse.partial_frames=0;
                unsafe { let _=windows::Win32::Graphics::Gdi::ValidateRect(Some(a.hwnd),None); }
            }
            let before=Processes::app();
            let start=Instant::now();
            let mut frames=0;
            while start.elapsed()<Duration::from_secs(4) {
                for a in &mut panes {
                    let seconds=a.pulse.second_pulses;
                    if a.poll(a.hwnd) || a.pulse.pending {
                        // 隐藏测试窗口没有可见的更新区。按实际登记的活动区域构造同样的局部绘制。
                        let areas=if a.pulse.second_pulses>seconds { &a.pulse.seconds } else { &a.pulse.areas };
                        a.pulse.dirty=Some(areas.iter().map(|&[x,y,w,h]|RECT {
                            left:(x*a.scale).floor() as i32-1,top:(y*a.scale).floor() as i32-1,
                            right:((x+w)*a.scale).ceil() as i32+1,bottom:((y+h)*a.scale).ceil() as i32+1
                        }).collect());
                        unsafe { let _=windows::Win32::Graphics::Gdi::ValidateRect(Some(a.hwnd),None); }
                        a.draw(a.hwnd).unwrap();
                        frames+=1;
                    }
                }
                std::thread::sleep(Duration::from_millis(16));
            }
            let after=Processes::app();
            let partial=panes.iter().map(|a|a.pulse.partial_frames).sum::<usize>();
            let kept=panes.iter().filter(|a|a.pulse.frame.is_some()).count();
            eprintln!("{label} {:?} · {:.2}s · CPU {:.0} ms · 私有工作集 {:.1} MiB · 重画 {frames} 局部 {partial} 缓存 {kept}",
                panes[0].size,start.elapsed().as_secs_f64(),after.seconds(&before)*1000.,after.bytes as f64/1048576.);
            if waiting || !active { assert_eq!((frames,kept),(0,0)); } else { assert!(frames>0 && partial>0); }
        }
        motion::enable(enabled);
        FRONT.set(None);
        for a in panes { let hwnd=a.hwnd; drop(a); unsafe { DestroyWindow(hwnd).unwrap(); } }
    }

    // 运行中会动的位置：标签行、工作行、底部状态条；等待审批时不发脉冲。
    #[test]
    fn running_frames_record_the_tab_row_work_line_and_status_bar() {
        use std::time::{Duration,Instant};
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.size=(1100,760);
        a.switch(true);
        let start=Instant::now()-Duration::from_secs(3);
        a.reader.begin("提问","Codex");
        a.reader.append("回复\n",true);
        a.chat.busy=true;
        a.chat.started=Some(start);
        a.chat.work.begin(start);
        a.reader.tail();
        a.draw(hwnd).unwrap();
        let w=a.size.0 as f32/a.scale;
        assert!(a.pulse.areas.iter().any(|r|r[1]==0. && r[2]==w),"标签行");
        assert!(a.work_shown.get() && a.pulse.areas.iter().any(|r|r[3]==super::super::working::ROW),"工作行");
        assert!(a.pulse.areas.iter().any(|r|r[0]==0. && r[2]==w && r[1]>200.),"底部状态条");
        assert!(a.pulse.frame.is_some(),"运行中保留上一帧");
        a.chat.busy=false;
        a.chat.started=None;
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }

    // 不经过聊天接收节拍的任务（CLI、子代理、等队友）也让标签图标动，只重画图标；做完或关掉动效就停。
    #[test]
    fn tab_icons_keep_moving_for_work_outside_the_chat_stream() {
        use super::super::{motion,working::clock,workspace::FRONT};
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.size=(1100,760);
        a.switch(true);
        assert!(a.create_slot());
        let enabled=motion::enabled();
        motion::enable(true);
        FRONT.set(Some(true));
        a.draw(hwnd).unwrap();
        assert!(a.sessions.beat.get().is_none() && a.pulse.frame.is_none(),"没有任务时不计时、不留上一帧");
        a.sessions.others[0].agents=1;
        a.draw(hwnd).unwrap();
        assert!(a.sessions.beat.get().is_some() && a.pulse.frame.is_some());
        // 已经画到这一格就不再重画。
        a.pulse.pending=false;
        loop {
            let now=clock();
            a.sessions.beat.set(Some(now));
            a.beat();
            if clock()==now { break }
            a.pulse.pending=false;
        }
        assert!(!a.pulse.pending);
        a.sessions.beat.set(Some(u64::MAX));
        a.beat();
        assert!(a.pulse.pending,"换到下一格");
        // 看不见时停在原处。
        a.pulse.pending=false;
        FRONT.set(Some(false));
        a.beat();
        assert!(!a.pulse.pending && a.sessions.beat.get().is_some());
        FRONT.set(Some(true));
        motion::enable(false);
        a.draw(hwnd).unwrap();
        assert!(a.sessions.beat.get().is_none(),"动效关闭");
        motion::enable(true);
        a.draw(hwnd).unwrap();
        a.sessions.others[0].agents=0;
        a.sessions.beat.set(Some(u64::MAX));
        a.pulse.pending=false;
        a.beat();
        assert!(a.sessions.beat.get().is_none() && !a.pulse.pending,"做完就停");
        FRONT.set(None);
        motion::enable(enabled);
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }

    // 停在 CLI 那一面时，别的标签在转也只重画那几个图标，CLI 画面沿用上一帧。
    #[test]
    fn a_moving_tab_icon_does_not_repaint_the_cli_face() {
        use super::super::{motion,terminal::tests::idle_cli,workspace::FRONT};
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.size=(1100,760);
        a.switch(true);
        assert!(a.create_slot());
        let _cli=idle_cli(&mut a);
        let enabled=motion::enabled();
        motion::enable(true);
        FRONT.set(Some(true));
        a.draw(hwnd).unwrap();
        assert!(a.cli_visible() && a.pulse.frame.is_none(),"没有东西在动就不留上一帧");
        a.sessions.others[0].agents=1;
        a.draw(hwnd).unwrap();
        let (w,h,before)=pixels(&a);
        // 图标换一格，同时 CLI 里也来了新内容：这一帧只动图标，CLI 的留给它自己那次重画。
        a.chat.terminal.as_mut().unwrap().show_for_test("第一行\r\n第二行");
        a.sessions.beat.set(Some(u64::MAX));
        a.beat();
        let strip=RECT { left:0,top:0,right:w as i32,bottom:34 };
        a.pulse.dirty=Some(vec![strip]);
        a.draw(hwnd).unwrap();
        assert_eq!(a.pulse.partial_frames,1);
        let (_,_,after)=pixels(&a);
        assert!((0..after.len()).filter(|&i|i/w as usize>=34).all(|i|after[i]==before[i]),"CLI 画面沿用上一帧");
        a.pulse.dirty=Some(vec![RECT { left:0,top:0,right:w as i32,bottom:h as i32 }]);
        a.draw(hwnd).unwrap();
        assert_eq!(a.pulse.partial_frames,1,"CLI 自己有新内容时画整帧");
        let (_,_,full)=pixels(&a);
        assert!((0..full.len()).any(|i|full[i]!=after[i]));
        FRONT.set(None);
        motion::enable(enabled);
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }

    // 没有动效相位变化、只跨秒时，标签行不在失效范围内，只重画工作行、状态条和底栏计时。
    #[test]
    fn a_bare_second_tick_leaves_the_tab_row_alone() {
        use std::time::{Duration,Instant};
        use super::super::workspace::FRONT;
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.size=(1100,760);
        a.switch(true);
        a.reader.begin("提问","Codex");
        a.chat.busy=true;
        let start=Instant::now()-Duration::from_secs(5);
        a.chat.started=Some(start);
        a.chat.work.begin(Instant::now());
        a.chat.meter.begin_at(start);
        a.draw(hwnd).unwrap();
        let w=a.size.0 as f32/a.scale;
        assert!(a.pulse.areas.iter().any(|r|r[1]==0. && r[2]==w),"标签行仍是会动的位置");
        assert!(!a.pulse.seconds.is_empty() && !a.pulse.seconds.iter().any(|r|r[1]==0. && r[3]==super::super::tabs::TOP),"按秒变化的位置不含标签行 {:?}",a.pulse.seconds);
        crate::window::motion::enable(false);
        FRONT.set(Some(true));
        let before=(a.pulse.pulses,a.pulse.second_pulses);
        assert!(!a.poll(hwnd));
        assert_eq!((a.pulse.pulses,a.pulse.second_pulses),(before.0+1,before.1+1),"动效关闭时跨秒只重画秒数所在的位置");
        assert!(!a.poll(hwnd));
        assert_eq!(a.pulse.pulses,before.0+1,"同一秒内不再重画");
        crate::window::motion::enable(true);
        FRONT.set(None);
        a.chat.busy=false;
        a.chat.started=None;
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }

    // 计时跨秒只重画会动的位置，不整窗格重画；等待审批静止不重画；不是真正前台时不重画。
    #[test]
    fn second_ticks_repaint_only_moving_areas_and_stay_still_while_awaiting_approval() {
        use std::time::{Duration,Instant};
        use super::super::workspace::FRONT;
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.size=(1100,760);
        a.switch(true);
        a.reader.begin("提问","Codex");
        a.chat.busy=true;
        let start=Instant::now()-Duration::from_secs(5);
        a.chat.started=Some(start);
        a.chat.work.begin(Instant::now());
        a.chat.meter.begin_at(start);
        a.draw(hwnd).unwrap();
        let h=a.size.1 as f32/a.scale;
        assert!(a.pulse.areas.iter().any(|r|r[1]+r[3]>=h-0.5 && r[3]<=super::super::FOOT+0.5),"底栏计时记为会动的位置 {:?}",a.pulse.areas);
        FRONT.set(Some(true));
        // 连续两次轮询可能跨过 100 毫秒动画帧，这里只核对秒表，等待审批时再开启动效。
        let enabled=crate::window::motion::enabled();
        crate::window::motion::enable(false);
        let before=a.pulse.pulses;
        assert!(!a.poll(hwnd),"跨秒不算整窗格更新");
        assert_eq!(a.pulse.pulses,before+1,"只让会动的位置失效");
        // 同一秒内不再重画。
        assert!(!a.poll(hwnd));
        assert_eq!(a.pulse.pulses,before+1);
        crate::window::motion::enable(enabled);
        // 等待审批：静止，跨秒也不重画。
        a.chat.tasks.ask_relay(7,"待确认".into(),"是否继续".into());
        a.chat.meter.begin_at(Instant::now()-Duration::from_secs(9));
        a.chat.work_second=u64::MAX;
        a.poll(hwnd);
        assert_eq!(a.pulse.pulses,before+1,"等待审批时不按秒重画");
        // 切到其他应用：不重画。
        a.chat.tasks=Default::default();
        FRONT.set(Some(false));
        a.chat.meter.begin_at(Instant::now()-Duration::from_secs(20));
        a.chat.work_second=u64::MAX;
        a.poll(hwnd);
        assert_eq!(a.pulse.pulses,before+1,"不在前台不重画");
        FRONT.set(None);
        a.chat.busy=false;
        a.chat.started=None;
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }
}
