//! 规则 22：运行中的 100 毫秒脉冲与协作条脉冲只重画会动的位置。
//! 会动的位置在每帧绘制时如实记下：标签行（运行圆点）、正文末尾的工作行、底部协作条与状态条、正文里运行中的子代理胶囊。
//! 脉冲只让这些位置失效；画的时候先用上一帧铺底，再把整帧绘制限制在失效区域内，呈现时也只交出这些区域。
//! 任何别处的失效（新文本、滚动、悬停、尺寸变化）都会并进同一块失效区域照常重画；区域覆盖整窗、尺寸或 DPI 变了、
//! 正在拖动分隔条或有翻页过渡时一律画整帧。
use windows::Win32::{Foundation::*,Graphics::{Direct2D::{ID2D1Bitmap1,Common::D2D_RECT_F},Gdi::*}};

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
    /// 其中按秒变化文字的位置（工作行、状态条、底栏计时、子代理胶囊）。只跨秒、没有动效相位变化时只让这些位置失效。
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

    /// 规则 22：只跨秒时只让按秒变化的位置失效，标签行等没变的位置不重画。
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

    /// 外部已自行让某块区域失效（例如后台会话的标签），仍按脉冲处理。
    pub(super) fn mark(&mut self) { self.pending=true; }
}

impl super::App {
    /// 脉冲：只重画会动的位置。
    pub(super) fn pulse_redraw(&mut self,hwnd:HWND) { self.pulse.invalidate(hwnd,self.scale); }

    /// 只跨秒（没有动效相位变化）：只重画秒数所在的位置。
    pub(super) fn second_redraw(&mut self,hwnd:HWND) { self.pulse.invalidate_seconds(hwnd,self.scale); }

    /// 是否需要保留上一帧：有会话在运行或协作进行中，下一次脉冲才可能局部重画。
    pub(super) fn keeps_frame(&self)->bool {
        #[cfg(test)]
        if self.pulse.keep { return true }
        self.chat.polling() || self.sessions.others.iter().any(super::chat::Chat::polling) || self.chat.relay.live()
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

    // 脉冲帧只改动失效区域：区域外与上一帧逐像素一致（哪怕正文已变），区域内与随后的整帧逐像素一致；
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

    // 规则 22：没有动效相位变化、只跨秒时，标签行不在失效范围内，只重画工作行、状态条和底栏计时。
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

    // 规则 22：计时跨秒只重画会动的位置（含底栏计时），不整窗格重画；等待审批静止不重画；不是真正前台时不重画。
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
        let before=a.pulse.pulses;
        assert!(!a.poll(hwnd),"跨秒不算整窗格更新");
        assert_eq!(a.pulse.pulses,before+1,"只让会动的位置失效");
        // 同一秒内不再重画。
        assert!(!a.poll(hwnd));
        assert_eq!(a.pulse.pulses,before+1);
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
