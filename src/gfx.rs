//! 绘图设备：一个 D3D11 设备和一个 D2D 上下文，画在交换链上，经 DirectComposition 挂到窗口。
//! 这里只管设备、交换链、呈现、动效图层、跟着显示器刷新的节拍和交回设备的内部缓冲，不画内容，也不决定哪一行有动效、滚到哪里、什么时候交回。
//!
//! 设备用 WARP（CPU 光栅化）而不是显卡：同一份绘制代码实测，静置时私有内存 WARP 7.1 MB、
//! 硬件设备 54.5 MB（多出的是显卡驱动）；滚动一格的重画 WARP 2.5 毫秒、硬件 1.2 毫秒。
//! 界面只在内容变化时重画，这点差距感觉不到。
//!
//! D2D 和 WARP 会为加快后面的绘制自己留着内部缓冲，连续画一阵（比如滚十几秒）以后私有内存多出好几 MB，静置时也不会自己放掉；
//! 连续绘制停下时由 `Gfx::trim` 交回，什么时候算停下由调用方定。
//!
//! 呼吸和旋转交给系统合成器播放，不重画主画面：主画面的图层下面挂一个裁成列表区的容器（子图层画在父图层的内容之上），
//! 每个要动的位置在容器里放一个小图层。竖轨和圆环各画成一小块图，同种的图层共用这块图，也共用同一段动画。
//!
//! 滚动动画跟着显示器的刷新走（`Pacer`）：刷新的时刻取自系统合成器的时钟。

use std::sync::mpsc::{self, Sender};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::*;

use crate::theme::{BAR_H, BREATHE_MIN, BREATHE_SECS, RAIL_CORNER, RAIL_W, RING_ART, ROW_H, SPIN_SECS};

/// 绘图设备：画东西用的上下文 `dc`、一支反复换色的纯色画刷，以及建交换链和图层用的设备
pub struct Gfx {
    d3d: ID3D11Device,
    dxgi: IDXGIFactory2,
    dcomp: IDCompositionDevice,
    pub dc: ID2D1DeviceContext,
    pub brush: ID2D1SolidColorBrush,
}

/// 窗口的绘制表面：画主画面的交换链，把它挂到窗口上的合成目标（只需要持有），和显示这条交换链的图层（动效的容器挂在它下面）
#[derive(Clone)]
pub struct Surface {
    pub swap: IDXGISwapChain1,
    _target: IDCompositionTarget,
    visual: IDCompositionVisual,
}

/// 动效的种类：呼吸的竖轨，旋转的圆环
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SpotKind {
    Rail,
    Ring,
}

/// 一个要放动效图层的位置：那块图左上角的窗口坐标（DIP）；`round` 为真时左下角按卡片圆角裁掉（卡片最后一行的竖轨），
/// `short` 为真时竖轨只留通用对话栏那么高
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spot {
    pub kind: SpotKind,
    pub x: f32,
    pub y: f32,
    pub round: bool,
    pub short: bool,
}

/// 动效图层：挂在主画面图层下的容器，竖轨和圆环两块共用的图（各是一条小交换链），呼吸、旋转两段动画，竖轨左下角的圆角裁剪，
/// 摆在各位置上的图层（带着各自的位置），以及两块图是按哪套主题（是否暗色）和缩放画的、图层是按哪个列表区和缩放摆的。
/// 主画面的交换链重建时整个丢掉重建
pub struct Motion {
    container: IDCompositionVisual,
    rail: IDXGISwapChain1,
    ring: IDXGISwapChain1,
    breathe: IDCompositionEffectGroup,
    spin: IDCompositionRotateTransform,
    corner: IDCompositionRectangleClip,
    /// 通用对话栏的竖轨：裁成对话栏那么高
    short: IDCompositionRectangleClip,
    layers: Vec<(Spot, IDCompositionVisual)>,
    drawn: Option<(bool, f32)>,
    placed: Option<((f32, f32), f32)>,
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
            Ok(Gfx { dxgi: CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?, dcomp: DCompositionCreateDevice(&dxgi_dev)?, d3d, dc, brush })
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

    /// 给窗口建一条 `w`×`h` 像素的交换链，经 DirectComposition 挂上去
    pub fn surface(&self, hwnd: HWND, w: u32, h: u32) -> Result<Surface> {
        unsafe {
            let swap = self.swap_chain(w, h)?;
            let target = self.dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = self.dcomp.CreateVisual()?;
            visual.SetContent(&swap)?;
            target.SetRoot(&visual)?;
            self.dcomp.Commit()?;
            Ok(Surface { swap, _target: target, visual })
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
    /// 这里等到那些命令真正画完。记录每帧耗时（带 `--trace` 启动）时每帧用；`trim` 交回之前也先用它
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

    /// 交回 D2D 和 WARP 为加快后面的绘制留着的内部缓冲：先等已经交出去的绘制画完（还在画的那一帧占着的缓冲丢不掉），
    /// 再让 D2D 丢掉它缓存的资源，最后让 D3D 设备丢掉内部缓冲（D2D 放手之后它们才丢得掉）。
    /// 画面、交换链、动效图层和这里建的画刷都不受影响；下一次画时按需再建，所以那一帧会慢一些。
    /// 在画完最后一帧、接下来要静置时调用：交回之后紧接着又画，缓冲马上又建回来
    pub fn trim(&self) {
        let _ = self.finish();
        unsafe {
            if let Ok(device) = self.dc.GetDevice() {
                device.ClearResources(0);
            }
            if let Ok(device) = self.d3d.cast::<IDXGIDevice3>() {
                device.Trim();
            }
        }
    }

    /// 建好放动效图层的容器（叠在主画面之上），以及呼吸、旋转两段交给系统合成器播放的动画；两块图由 `motion_art` 来画
    pub fn motion_new(&self, s: &Surface) -> Result<Motion> {
        unsafe {
            // 子图层画在父图层的内容之上：容器挂在主画面的图层下面，就叠在主画面上
            let container = self.dcomp.CreateVisual()?;
            s.visual.AddVisual(&container, false, None::<&IDCompositionVisual>)?;
            // 呼吸：不透明度按正弦在 1 和最低值之间来回，从 1 开始
            let breathe = self.dcomp.CreateEffectGroup()?;
            let wave = self.dcomp.CreateAnimation()?;
            wave.AddSinusoidal(0.0, (1.0 + BREATHE_MIN) / 2.0, (1.0 - BREATHE_MIN) / 2.0, 1.0 / BREATHE_SECS, 90.0)?;
            breathe.SetOpacity(&wave)?;
            // 旋转：匀速转一圈，再从头重复
            let spin = self.dcomp.CreateRotateTransform()?;
            let turn = self.dcomp.CreateAnimation()?;
            turn.AddCubic(0.0, 0.0, 360.0 / SPIN_SECS, 0.0, 0.0)?;
            turn.AddRepeat(SPIN_SECS as f64, SPIN_SECS as f64)?;
            spin.SetAngle(&turn)?;
            Ok(Motion {
                container,
                rail: self.swap_chain(1, 1)?,
                ring: self.swap_chain(1, 1)?,
                breathe,
                spin,
                corner: self.dcomp.CreateRectangleClip()?,
                short: self.dcomp.CreateRectangleClip()?,
                layers: Vec::new(),
                drawn: None,
                placed: None,
            })
        }
    }

    /// 把竖轨和圆环各画成一小块图，同一种动效的所有图层共用一块：`rail`、`ring` 从画布左上角画起，
    /// 画布按缩放 `scale` 换算 DIP。主题（`dark`）和缩放都没变时什么都不做
    pub fn motion_art(&self, m: &mut Motion, dark: bool, scale: f32, rail: &dyn Fn(&ID2D1DeviceContext), ring: &dyn Fn(&ID2D1DeviceContext)) -> Result<()> {
        if m.drawn == Some((dark, scale)) {
            return Ok(());
        }
        let px = |dip: f32| (dip * scale).ceil() as u32;
        for (swap, (w, h), paint) in [(&m.rail, (RAIL_W, ROW_H), rail), (&m.ring, (RING_ART, RING_ART), ring)] {
            self.resize(swap, px(w), px(h))?;
            self.bind(swap, scale * 96.0)?;
            unsafe {
                self.dc.BeginDraw();
                self.dc.Clear(None);
                paint(&self.dc);
                self.dc.EndDraw(None, None)?;
            }
            self.present(swap)?;
        }
        // 竖轨左下角的圆角和圆环的旋转中心都跟着图的像素尺寸
        unsafe {
            m.corner.SetLeft2(0.0)?;
            m.corner.SetTop2(0.0)?;
            m.corner.SetRight2(RAIL_W * scale)?;
            m.corner.SetBottom2(ROW_H * scale)?;
            m.corner.SetBottomLeftRadiusX2(RAIL_CORNER * scale)?;
            m.corner.SetBottomLeftRadiusY2(RAIL_CORNER * scale)?;
            m.short.SetLeft2(0.0)?;
            m.short.SetTop2(0.0)?;
            m.short.SetRight2(RAIL_W * scale)?;
            m.short.SetBottom2((BAR_H * scale).round())?;
            m.spin.SetCenterX2(RING_ART / 2.0 * scale)?;
            m.spin.SetCenterY2(RING_ART / 2.0 * scale)?;
        }
        m.drawn = Some((dark, scale));
        Ok(())
    }

    /// 一个新的动效图层：竖轨用共用的竖轨图和呼吸，`round` 时左下角裁成圆角；圆环用共用的圆环图和旋转
    fn layer(&self, m: &Motion, spot: &Spot) -> Result<IDCompositionVisual> {
        unsafe {
            let v = self.dcomp.CreateVisual()?;
            match spot.kind {
                SpotKind::Rail => {
                    v.SetContent(&m.rail)?;
                    v.SetEffect(&m.breathe)?;
                    if spot.short {
                        v.SetClip(&m.short)?;
                    } else if spot.round {
                        v.SetClip(&m.corner)?;
                    }
                }
                SpotKind::Ring => {
                    v.SetContent(&m.ring)?;
                    v.SetTransform(&m.spin)?;
                }
            }
            Ok(v)
        }
    }

    /// 把动效图层摆到这一帧的位置 `spots` 上：同一序号上种类相同的图层挪过去，不同的换成新的，多的撤掉、少的补上。
    /// 容器裁成列表区 `area`（上沿、下沿，窗口坐标 DIP），露出列表区的部分不显示；位置按缩放 `scale` 换成整像素。
    /// 位置、列表区和缩放都和上一帧一样时什么都不做
    pub fn motion(&self, m: &mut Motion, spots: &[Spot], area: (f32, f32), scale: f32) -> Result<()> {
        if m.placed == Some((area, scale)) && m.layers.iter().map(|(spot, _)| spot).eq(spots) {
            return Ok(());
        }
        let px = |dip: f32| (dip * scale).round();
        unsafe {
            m.container.SetClip2(&D2D_RECT_F { left: -f32::MAX, top: px(area.0), right: f32::MAX, bottom: px(area.1) })?;
            for (_, v) in m.layers.drain(spots.len().min(m.layers.len())..) {
                m.container.RemoveVisual(&v)?;
            }
            for (i, spot) in spots.iter().enumerate() {
                if !m.layers.get(i).is_some_and(|(old, _)| (old.kind, old.round, old.short) == (spot.kind, spot.round, spot.short)) {
                    let v = self.layer(m, spot)?;
                    m.container.AddVisual(&v, false, None::<&IDCompositionVisual>)?;
                    match m.layers.get_mut(i) {
                        Some(old) => {
                            m.container.RemoveVisual(&old.1)?;
                            old.1 = v;
                        }
                        None => m.layers.push((*spot, v)),
                    }
                }
                let (placed, v) = &mut m.layers[i];
                v.SetOffsetX2(px(spot.x))?;
                v.SetOffsetY2(px(spot.y))?;
                *placed = *spot;
            }
            self.dcomp.Commit()?;
        }
        m.placed = Some((area, scale));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// 在一个不显示的顶层窗口上建好交换链和动效图层，交给 `test`，用完关掉窗口
    fn with_motion(test: impl FnOnce(&Gfx, &mut Motion)) {
        unsafe {
            let hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, w!("STATIC"), PCWSTR::null(), WS_POPUP, 0, 0, 200, 200, None, None, None, None).expect("建隐藏窗口失败");
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
            let gfx = Gfx::new(&d2d).unwrap();
            let s = gfx.surface(hwnd, 200, 200).unwrap();
            let mut m = gfx.motion_new(&s).unwrap();
            test(&gfx, &mut m);
            let _ = DestroyWindow(hwnd);
        }
    }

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

    #[test]
    fn motion_art_is_drawn_once_per_theme_and_scale() {
        with_motion(|gfx, m| {
            let (rails, rings) = (Cell::new(0), Cell::new(0));
            let mut art = |dark: bool, scale: f32| {
                gfx.motion_art(m, dark, scale, &|_| rails.set(rails.get() + 1), &|_| rings.set(rings.get() + 1)).unwrap();
                (rails.get(), rings.get())
            };
            // 第一次两块都画；主题和缩放都没变时不再画；换了主题或缩放，两块各重画一次
            assert_eq!(art(true, 1.0), (1, 1));
            assert_eq!(art(true, 1.0), (1, 1));
            assert_eq!(art(false, 1.0), (2, 2));
            assert_eq!(art(false, 1.5), (3, 3));
            assert_eq!(art(false, 1.5), (3, 3));
        });
    }

    #[test]
    fn motion_layers_follow_the_spots_of_each_frame() {
        // 同一组动效图层先后摆到几帧的位置上，看图层的增减和复用
        with_motion(|gfx, m| {
            gfx.motion_art(m, true, 1.0, &|_| {}, &|_| {}).unwrap();
            let rail = |y: f32, round: bool| Spot { kind: SpotKind::Rail, x: 15.0, y, round, short: false };
            let ring = |y: f32| Spot { kind: SpotKind::Ring, x: 32.5, y, round: false, short: false };
            let area = (44.0, 172.0);
            let placed = |m: &Motion| m.layers.iter().map(|(spot, _)| *spot).collect::<Vec<_>>();
            let visuals = |m: &Motion| m.layers.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>();

            let first = [rail(99.0, false), ring(191.0), rail(259.0, true)];
            gfx.motion(m, &first, area, 1.0).unwrap();
            assert_eq!(placed(m), first);
            let before = visuals(m);
            // 位置和上一帧一样：图层原封不动
            gfx.motion(m, &first, area, 1.0).unwrap();
            assert_eq!(visuals(m), before);
            // 滚动了：同样的图层挪到新位置，不重建
            let scrolled = first.map(|spot| Spot { y: spot.y - 40.0, ..spot });
            gfx.motion(m, &scrolled, area, 1.0).unwrap();
            assert_eq!(placed(m), scrolled);
            assert_eq!(visuals(m), before);
            // 一行从运行中变成待确认、最后一行不见了：种类不同的那个换成新图层，多的撤掉
            let changed = [scrolled[0], rail(151.0, false)];
            gfx.motion(m, &changed, area, 1.0).unwrap();
            assert_eq!(placed(m), changed);
            let after = visuals(m);
            assert_eq!(after[0], before[0]);
            assert_ne!(after[1], before[1]);
            // 少的补上
            let more = [changed[0], changed[1], ring(231.0)];
            gfx.motion(m, &more, area, 1.0).unwrap();
            assert_eq!(placed(m), more);
            // Orca 断开：一个都不留
            gfx.motion(m, &[], area, 1.0).unwrap();
            assert!(m.layers.is_empty());
        });
    }
}
