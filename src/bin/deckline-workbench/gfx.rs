//! 工作台用 D3D11 和 D2D 绘制窗口，通过 DirectComposition 显示画面并跟随显示器刷新。
//!
//! 设备用 WARP（CPU 光栅化）而不是显卡：同一份绘制代码实测，静置时私有内存 WARP 7.1 MB、
//! 硬件设备 54.5 MB（多出的是显卡驱动）；滚动一格的重画 WARP 2.5 毫秒、硬件 1.2 毫秒。
//! 界面只在内容变化时重画，这点差距感觉不到。

use std::sync::mpsc::{self, Sender};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
#[cfg(test)]
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::*;

/// 绘图设备：画东西用的上下文 `dc`、一支反复换色的纯色画刷，以及建交换链和图层用的设备
pub struct Gfx {
    d3d: ID3D11Device,
    dxgi: IDXGIFactory2,
    dcomp: IDCompositionDevice,
    pub dc: ID2D1DeviceContext,
    pub brush: ID2D1SolidColorBrush,
    /// 纯色底：4×4 的一小块，窗口和各栏共用，由合成器放大铺满
    fill: std::cell::OnceCell<IDXGISwapChain1>,
}

/// 窗口的绘制表面：画主画面的交换链，把它挂到窗口上的合成目标（只需要持有），和显示这条交换链的图层
#[derive(Clone)]
pub struct Surface {
    pub swap: IDXGISwapChain1,
    target: Option<IDCompositionTarget>,
    visual: IDCompositionVisual,
}

/// 刷新节拍投递给窗口的消息。wParam 为 1：显示器刷新了一次；为 0：这一拍没等到刷新，现在没有刷新可跟（屏幕关着，或合成器的时钟一直不来）
pub const WM_APP_FRAME: u32 = WM_APP + 2;

/// 等一次刷新最多等多久（毫秒）：合成器的时钟一直不来时也不卡住。没有哪台显示器慢到 100 毫秒才刷新一次，等满了就当作现在没有刷新可跟
const REFRESH_WAIT_MS: u32 = 100;

/// 跟着显示器刷新的节拍：要一拍，就在显示器下一次刷新时给窗口投递一条 `WM_APP_FRAME`，要一次投递一次。
/// 刷新的时刻取自系统合成器的时钟。等它只能阻塞着等，所以放在单独的线程里，界面线程照常处理消息；
/// 没人要节拍时这个线程停在通道上不醒，不占 CPU，也不改系统定时器的精度。线程只带着窗口句柄的整数值，不持有别的系统资源。
/// 没等到刷新时（屏幕关着时合成器的时钟立刻返回，时钟一直不来时等到超时）这一拍照样投递，标明没有刷新
pub struct Pacer(Sender<()>);

impl Pacer {
    /// 起等刷新的线程，节拍投递给窗口 `hwnd`（句柄的整数值）。`Pacer` 丢掉后，线程把手上那一拍（如果有）投递完就退出
    pub fn new(hwnd: usize) -> Pacer {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            while rx.recv().is_ok() {
                let refreshed = unsafe { DCompositionWaitForCompositorClock(None, REFRESH_WAIT_MS) } == WAIT_OBJECT_0.0;
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as _)), WM_APP_FRAME, WPARAM(refreshed as usize), LPARAM(0));
                }
            }
        });
        Pacer(tx)
    }

    /// 要下一拍：显示器下一次刷新时投递一条 `WM_APP_FRAME`。连要几次就依次投递几拍，所以调用方自己保证同一时刻最多要着一拍
    pub fn next(&self) {
        let _ = self.0.send(());
    }
}

/// 测试用：等窗口 `hwnd`（属于调用的线程）收到下一拍，给出这一拍有没有跟上刷新；最多等 2 秒，等不到为空。
/// 消息一到就醒，所以等得再久也不拖慢通过的用例；等这么久只是为了机器忙、线程排不上时也不误报
#[cfg(test)]
pub fn next_beat(hwnd: HWND) -> Option<bool> {
    beat_within(hwnd, 2_000)
}

/// 测试用：窗口 `hwnd`（属于调用的线程）在 150 毫秒里没有收到节拍。等一次刷新最多 100 毫秒，有一拍要着的话通常早已来了；
/// 机器忙时它可能来得更晚，那只会让这项检查漏报，不会误报
#[cfg(test)]
pub fn no_beat(hwnd: HWND) -> bool {
    beat_within(hwnd, 150).is_none()
}

/// 等窗口 `hwnd` 收到下一拍，最多等 `ms` 毫秒；收到时给出这一拍有没有跟上刷新，等不到为空。消息一到就醒，不受系统定时器精度的影响
#[cfg(test)]
fn beat_within(hwnd: HWND, ms: u64) -> Option<bool> {
    use std::time::{Duration, Instant};
    use windows::Win32::UI::WindowsAndMessaging::{MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_POSTMESSAGE};
    let until = Instant::now() + Duration::from_millis(ms);
    let mut msg = MSG::default();
    loop {
        if unsafe { PeekMessageW(&mut msg, Some(hwnd), WM_APP_FRAME, WM_APP_FRAME, PM_REMOVE) }.as_bool() {
            return Some(msg.wParam.0 != 0);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        unsafe {
            MsgWaitForMultipleObjects(None, false, left.as_millis() as u32 + 1, QS_POSTMESSAGE);
        }
    }
}

impl Gfx {
    /// 建好 WARP 设备、D2D 上下文和画刷
    pub fn new(factory: &ID2D1Factory1) -> Result<Gfx> {
        unsafe {
            let mut d3d = None;
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None)?;
            let d3d = d3d.unwrap();
            let dxgi_dev: IDXGIDevice = d3d.cast()?;
            let dc = factory.CreateDevice(&dxgi_dev)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let brush = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
            Ok(Gfx { dxgi: CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?, dcomp: DCompositionCreateDevice(&dxgi_dev)?, d3d, dc, brush, fill: std::cell::OnceCell::new() })
        }
    }

    /// 一条 `w`×`h` 像素、带透明度、交给合成器的交换链
    fn swap_chain(&self, w: u32, h: u32) -> Result<IDXGISwapChain1> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w.max(1),
            Height: h.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        unsafe { self.dxgi.CreateSwapChainForComposition(&self.d3d, &desc, None) }
    }

    /// 通知淡出时只调整合成图层，保留原始绘制内容。
    pub fn surface_opacity(&self,s:&Surface,alpha:f32)->Result<()> {
        unsafe {
            let group=self.dcomp.CreateEffectGroup()?;
            group.SetOpacity2(alpha)?;
            s.visual.SetEffect(&group)?;
            self.dcomp.Commit()
        }
    }

    /// 带原生输入框的窗口把交换链放在子窗口下方，避免覆盖输入法和选区。
    pub fn surface_at(&self, hwnd: HWND, w: u32, h: u32, above_children: bool) -> Result<Surface> {
        unsafe {
            let swap = self.swap_chain(w, h)?;
            let target = self.dcomp.CreateTargetForHwnd(hwnd, above_children)?;
            let visual = self.dcomp.CreateVisual()?;
            visual.SetContent(&swap)?;
            target.SetRoot(&visual)?;
            self.dcomp.Commit()?;
            Ok(Surface { swap, target: Some(target), visual })
        }
    }

    /// 设备是否已经不能用：显存或内存耗尽、桌面合成器重启之后，继续画只会停在旧画面。
    pub fn lost(&self) -> bool {
        unsafe { self.d3d.GetDeviceRemovedReason().is_err() || !self.dcomp.CheckDeviceState().is_ok_and(|valid| valid.as_bool()) }
    }

    /// 放开窗口上的旧合成目标。同一窗口只能挂一个，换设备前必须先放开。
    pub fn detach(&self, s: &mut Surface) {
        if let Some(target) = s.target.take() {
            unsafe {
                let _ = target.SetRoot(None);
                drop(target);
                let _ = self.dcomp.Commit();
            }
        }
    }

    /// 把窗口从旧设备 `old` 换到这台设备上。先建 1×1 的表面，下次绘制再按窗口大小调整。
    pub fn adopt(self: &std::rc::Rc<Self>, old: &mut std::rc::Rc<Self>, s: &mut Surface, hwnd: HWND) -> Result<()> {
        old.detach(s);
        *s = self.pane_surface(hwnd)?;
        *old = self.clone();
        Ok(())
    }

    /// 涂好共用的纯色底，换主题时再涂一次
    pub fn paint_fill(&self, color: D2D1_COLOR_F) -> Result<()> {
        if self.fill.get().is_none() {
            let _ = self.fill.set(self.swap_chain(4, 4)?);
        }
        let swap = &self.fill.get().unwrap();
        self.bind(swap, 96.)?;
        unsafe {
            self.dc.BeginDraw();
            self.dc.Clear(Some(&color));
            self.dc.EndDraw(None, None)?;
        }
        self.present(swap)
    }

    /// 显示纯色底的图层。每边留一个采样像素，中间两个覆盖 Win32 窗口坐标范围，合成器按客户区裁剪
    fn fill_visual(&self) -> Result<IDCompositionVisual> {
        unsafe {
            let visual = self.dcomp.CreateVisual()?;
            if let Some(swap) = self.fill.get() {
                visual.SetContent(swap)?;
            }
            let mut m = windows_numerics::Matrix3x2::scale(16384., 16384.);
            m.M31 = -16384.;
            m.M32 = -16384.;
            visual.SetTransform2(&m)?;
            Ok(visual)
        }
    }

    /// 无重定向位图的父窗在子窗口重新布局时也要遮住桌面。只铺纯色底，不缩放文字。
    pub fn backdrop(&self, hwnd: HWND) -> Result<Surface> {
        unsafe {
            let target = self.dcomp.CreateTargetForHwnd(hwnd, false)?;
            let visual = self.fill_visual()?;
            target.SetRoot(&visual)?;
            self.dcomp.Commit()?;
            Ok(Surface { swap: self.fill.get().ok_or_else(|| Error::from(E_POINTER))?.clone(), target: Some(target), visual })
        }
    }

    /// 一栏的表面，下面垫着纯色底。拖动时这一栏先变大、新画面随后才画好，中间那一瞬露出的是底色，不是后面的软件。
    /// 父窗口的底透不过子窗口，所以每一栏都要自己垫。
    pub fn pane_surface(&self, hwnd: HWND) -> Result<Surface> {
        unsafe {
            let swap = self.swap_chain(1, 1)?;
            let target = self.dcomp.CreateTargetForHwnd(hwnd, false)?;
            let (root, back, visual) = (self.dcomp.CreateVisual()?, self.fill_visual()?, self.dcomp.CreateVisual()?);
            visual.SetContent(&swap)?;
            root.AddVisual(&back, false, None)?;
            root.AddVisual(&visual, true, &back)?;
            target.SetRoot(&root)?;
            self.dcomp.Commit()?;
            Ok(Surface { swap, target: Some(target), visual })
        }
    }

    /// 把绘制目标切到交换链 `swap` 的后台缓冲，按 `dpi` 换算 DIP；之后正常 BeginDraw
    pub fn bind(&self, swap: &IDXGISwapChain1, dpi: f32) -> Result<()> {
        unsafe {
            let buf: IDXGISurface = swap.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bmp = self.dc.CreateBitmapFromDxgiSurface(&buf, Some(&props))?;
            self.dc.SetTarget(&bmp);
            self.dc.SetDpi(dpi, dpi);
            Ok(())
        }
    }

    /// EndDraw 之后调用：解绑并呈现交换链 `swap`（不等垂直同步）
    pub fn present(&self, swap: &IDXGISwapChain1) -> Result<()> {
        unsafe {
            self.dc.SetTarget(None);
            swap.Present(0, DXGI_PRESENT(0)).ok()
        }
    }

    /// 交换链 `swap` 的缓冲改成 `w`×`h` 像素；缓冲还绑在绘制目标上时改不了，所以先解绑
    pub fn resize(&self, swap: &IDXGISwapChain1, w: u32, h: u32) -> Result<()> {
        unsafe {
            self.dc.SetTarget(None);
            swap.ResizeBuffers(0, w.max(1), h.max(1), DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
        }
    }

    /// 等设备把已经交出去的绘制做完再返回。WARP 在自己的线程上光栅化，`EndDraw` 只是把命令交出去，
    /// 这里等到那些命令真正画完。
    #[cfg(test)]
    pub fn finish(&self) -> Result<()> {
        unsafe {
            let device: ID3D11Device5 = self.d3d.cast()?;
            let context: ID3D11DeviceContext4 = self.d3d.GetImmediateContext()?.cast()?;
            let mut fence: Option<ID3D11Fence> = None;
            device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)?;
            let fence = fence.ok_or_else(|| Error::from(E_POINTER))?;
            // 标记排在已交出的命令后面；立刻把命令送出去，免得它们还留在缓冲里、标记永远等不到
            context.Signal(&fence, 1)?;
            context.Flush();
            let done = CreateEventW(None, false, false, None)?;
            let waited = fence.SetEventOnCompletion(1, done).map(|()| {
                WaitForSingleObject(done, INFINITE);
            });
            let _ = CloseHandle(done);
            waited
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn waiting_for_the_device_returns_only_after_the_handed_over_drawing_is_done() {
        unsafe {
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
            let gfx = Gfx::new(&d2d).unwrap();
            // 在一块大位图上画满东西交出去，后面跟一个「做到这里了」的标记
            let size = D2D_SIZE_U { width: 2000, height: 2000 };
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                ..Default::default()
            };
            let target = gfx.dc.CreateBitmap(size, None, 0, &props).unwrap();
            gfx.dc.SetTarget(&target);
            gfx.dc.BeginDraw();
            for i in 0..200 {
                let r = i as f32 * 5.0;
                gfx.dc.FillEllipse(&D2D1_ELLIPSE { point: windows_numerics::Vector2 { X: 1000.0, Y: 1000.0 }, radiusX: 1000.0 - r, radiusY: 900.0 - r }, &gfx.brush);
            }
            gfx.dc.EndDraw(None, None).unwrap();
            let context = gfx.d3d.GetImmediateContext().unwrap();
            let mut mark = None;
            gfx.d3d.CreateQuery(&D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 }, Some(&mut mark)).unwrap();
            let mark = mark.unwrap();
            context.End(&mark);
            // 等完以后，不再催设备，标记之前交出去的也都已经做完
            gfx.finish().unwrap();
            let mut done = BOOL(0);
            let _ = context.GetData(&mark, Some(&mut done as *mut BOOL as *mut _), size_of::<BOOL>() as u32, D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32);
            assert!(done.as_bool());
        }
    }

    /// 一个只收消息、不显示的窗口，节拍投递到它这里
    fn beat_window() -> HWND {
        unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).expect("建隐藏窗口失败") }
    }

    #[test]
    fn a_beat_comes_once_per_request_and_none_without_a_request() {
        let hwnd = beat_window();
        let pacer = Pacer::new(hwnd.0 as usize);
        // 没人要：什么都不来
        assert!(no_beat(hwnd));
        // 要一拍：来一条（显示器下一次刷新时；没有刷新可跟时最晚等到超时），只来一条
        for _ in 0..3 {
            pacer.next();
            assert!(next_beat(hwnd).is_some(), "要了一拍没来");
            assert!(no_beat(hwnd), "要一次来了不止一条");
        }
        // 连要两次：依次来两条，不多不少
        pacer.next();
        pacer.next();
        assert!(next_beat(hwnd).is_some() && next_beat(hwnd).is_some(), "连要两次没来两条");
        assert!(no_beat(hwnd), "连要两次来了不止两条");
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    /// 合成器现在的刷新周期（毫秒）；读不到刷新率时为 0
    fn refresh_period_ms() -> f64 {
        let d2d: ID2D1Factory1 = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap() };
        let rate = unsafe { Gfx::new(&d2d).unwrap().dcomp.GetFrameStatistics().unwrap().currentCompositionRate };
        if rate.Numerator == 0 { 0.0 } else { 1000.0 * rate.Denominator as f64 / rate.Numerator as f64 }
    }

    #[test]
    fn beats_one_after_another_never_come_sooner_than_the_display_refreshes() {
        // 每来一拍就要下一拍。每一拍都等的是要了它之后的那一次刷新，所以从要第一拍到收到第 n 拍，至少跨过 n - 1 个刷新周期；
        // 机器忙时节拍只会来得更晚，不会更早，这项检查不受机器忙闲影响。晚多少不在这里查：滚动时的帧间隔由量测脚本量
        const N: usize = 30;
        let hwnd = beat_window();
        let pacer = Pacer::new(hwnd.0 as usize);
        let period = refresh_period_ms();
        let asked = std::time::Instant::now();
        let mut all_refreshed = true;
        for _ in 0..N {
            pacer.next();
            all_refreshed &= next_beat(hwnd).expect("要了一拍没来");
        }
        let span = asked.elapsed().as_secs_f64() * 1000.0;
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        // 屏幕关着、合成器的时钟不来时，没跟上刷新的拍照样都来了（上面已查），不卡住；这时没有刷新周期可比。
        // 刷新的时刻有少许抖动，留半个周期的余量；刷新率在量的过程中变了（动态刷新率）就按短的那个周期算
        if all_refreshed {
            let period = period.min(refresh_period_ms());
            assert!(span >= (N as f64 - 1.5) * period, "{N} 拍只用了 {span:.1} 毫秒，刷新周期 {period:.2} 毫秒");
        }
    }
}
