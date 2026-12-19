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
//! 状态动效交给系统合成器播放，不重画主画面：主画面的图层下面挂一个裁成列表区的容器（子图层画在父图层的内容之上），
//! 每个要动的位置在容器里放一个小图层。每种动效的图（竖轨、圆环、菱形、微环、光段，外框和微光沿边的一小截）各画一块，
//! 同种的图层共用这块图，也共用同一段动画；外框上流动的光是沿边拉长的那一截加上随时间移动的裁剪，微光沿边拉长后整体呼吸。
//!
//! 滚动动画跟着显示器的刷新走（`Pacer`）：刷新的时刻取自系统合成器的时钟。

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Sender};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Memory::{GetProcessHeap, HEAP_FLAGS, HeapCompact};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::*;

use crate::theme::*;

/// 绘图设备：画东西用的上下文 `dc`、一支反复换色的纯色画刷，以及建交换链和图层用的设备
pub struct Gfx {
    d3d: ID3D11Device,
    dxgi: IDXGIFactory2,
    dcomp: IDCompositionDevice,
    pub dc: ID2D1DeviceContext,
    pub brush: ID2D1SolidColorBrush,
    /// 叫整理线程过一会儿整理进程堆（见 `compactor`）
    compact: Sender<()>,
}

/// 窗口的绘制表面：画主画面的交换链，把它挂到窗口上的合成目标（只需要持有），和显示这条交换链的图层（动效的容器挂在它下面）
#[derive(Clone)]
pub struct Surface {
    pub swap: IDXGISwapChain1,
    _target: IDCompositionTarget,
    visual: IDCompositionVisual,
}

/// 状态外框和内缘微光的色调：待确认、完成未看
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tone {
    Confirm,
    Done,
}

/// 一行的哪条边，按顺时针
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

const SIDES: [Side; 4] = [Side::Top, Side::Right, Side::Bottom, Side::Left];

impl Side {
    /// 横着的边（上、下）
    pub fn across(self) -> bool {
        matches!(self, Side::Top | Side::Bottom)
    }
}

/// 动效图层用到的一块图，同种的图层共用一块
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Art {
    /// 待确认的竖轨：宽 `RAIL_W`、高一行
    Rail,
    /// 运行中的圆环
    Ring,
    /// 待确认的菱形
    Diamond,
    /// 完成未看圆点外扩散的微环
    Halo,
    /// 运行中竖轨上流动的光段；为真时是对话栏竖轨上的（矮一些）
    Flow(bool),
    /// 外框上流动的光：沿边 1 DIP 长的一截，拉长到边长
    Beam(Tone, Side),
    /// 内缘微光呼吸到最浓时多出的那层：沿边 1 DIP 长的一截，拉长到边长
    Glow(Tone, Side),
}

impl Art {
    /// 所有的图
    pub fn all() -> Vec<Art> {
        let mut out = vec![Art::Rail, Art::Ring, Art::Diamond, Art::Halo, Art::Flow(false), Art::Flow(true)];
        for tone in [Tone::Confirm, Tone::Done] {
            out.extend(SIDES.map(|side| Art::Beam(tone, side)));
            out.extend(SIDES.map(|side| Art::Glow(tone, side)));
        }
        out
    }

    /// 图的宽和高（DIP）。沿边拉长的图沿边只有 1 DIP，画的时候沿边一律画满
    pub fn size(self) -> (f32, f32) {
        let strip = |side: Side, thick: f32| if side.across() { (1.0, thick) } else { (thick, 1.0) };
        match self {
            Art::Rail => (RAIL_W, ROW_H),
            Art::Ring | Art::Diamond => (RING_ART, RING_ART),
            Art::Halo => (HALO_ART, HALO_ART),
            Art::Flow(short) => (RAIL_W, FLOW_LEN * if short { BAR_H } else { ROW_H }),
            Art::Beam(_, side) => strip(side, BEAM_ART),
            Art::Glow(_, side) => strip(side, GLOW_HI_DEPTH),
        }
    }
}

/// 动效的种类
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SpotKind {
    /// 待确认的竖轨呼吸
    Rail,
    /// 运行中的圆环旋转
    Ring,
    /// 待确认的菱形和竖轨同频呼吸
    Diamond,
    /// 完成未看的圆点外间隔扩散微环
    Halo,
    /// 运行中的竖轨上光段自上而下流动；为真时是对话栏的竖轨（光段矮一些）
    Flow(bool),
    /// 整行外框上的光段绕一圈流动
    Frame(Tone),
    /// 整行内缘微光呼吸
    Glow(Tone),
}

/// 一个要放动效图层的位置：左上角的窗口坐标和宽高（DIP）。竖轨、光段、外框、微光按这个宽高；圆环、菱形、微环就是图的大小
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spot {
    pub kind: SpotKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// 动效图层：挂在主画面图层下的容器，各块共用的图（各是一条小交换链），各段共用的动画，按尺寸（像素）建的裁剪、拉长和流动，
/// 摆在各位置上的图层（带着各自的位置），以及图是按哪套主题（是否暗色）和缩放画的、图层是按哪个列表区和缩放摆的。
/// 主画面的交换链重建时整个丢掉重建
pub struct Motion {
    container: IDCompositionVisual,
    arts: HashMap<Art, IDXGISwapChain1>,
    /// 竖轨、菱形的呼吸；圆环的旋转；微环的放大和淡出；两种色调的微光呼吸
    breathe: IDCompositionEffectGroup,
    glyph_breathe: IDCompositionEffectGroup,
    spin: IDCompositionRotateTransform,
    halo_scale: IDCompositionScaleTransform,
    halo_fade: IDCompositionEffectGroup,
    glow_breathe: [IDCompositionEffectGroup; 2],
    /// 竖轨按高度（像素）的裁剪
    rail_clips: HashMap<u32, IDCompositionRectangleClip>,
    /// 光段按竖轨高度（像素）的流动
    flows: HashMap<u32, IDCompositionAnimation>,
    /// 外框流动的裁剪：按色调和行的宽高（像素），每段光一组，每组上右下左四条边各一个
    beams: HashMap<(Tone, u32, u32), Vec<[IDCompositionRectangleClip; 4]>>,
    /// 沿边拉长：按边长（像素）和横竖，以及那块图沿边有几个像素
    stretch: HashMap<(u32, bool, u32), IDCompositionScaleTransform>,
    layers: Vec<(Spot, IDCompositionVisual)>,
    drawn: Option<(bool, f32)>,
    placed: Option<((f32, f32), f32)>,
}

/// 交回内部缓冲之后过多久整理进程堆：WARP 在自己的线程上陆续放掉连续绘制攒下的内存，当场整理赶不上（实测要隔一两秒）
const COMPACT_AFTER: std::time::Duration = std::time::Duration::from_secs(2);

/// 整理进程堆的线程：收到请求后安静 `COMPACT_AFTER` 才整理（其间又来请求就从那时重新计时），把放掉、还占着的页交回系统。
/// 不整理时这些页可能一直算在进程的私有内存里；返回叫它的通道，通道丢掉时线程结束
fn compactor() -> Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        while rx.recv().is_ok() {
            while rx.recv_timeout(COMPACT_AFTER).is_ok() {}
            if let Ok(heap) = unsafe { GetProcessHeap() } {
                unsafe { HeapCompact(heap, HEAP_FLAGS(0)) };
            }
        }
    });
    tx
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
            Ok(Gfx { dxgi: CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?, dcomp: DCompositionCreateDevice(&dxgi_dev)?, d3d, dc, brush, compact: compactor() })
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
        self.surface_at(hwnd,w,h,true)
    }

    /// 通知淡出时只调整合成图层，保留原始绘制内容。
    #[allow(dead_code)]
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
            Ok(Surface { swap, _target: target, visual })
        }
    }

    /// 无重定向位图的父窗在子窗口重新布局时也要遮住桌面。只放大纯色底，不缩放文字。
    #[allow(dead_code)]
    pub fn backdrop(&self, hwnd: HWND, color: D2D1_COLOR_F) -> Result<Surface> {
        let s = self.surface_at(hwnd, 4, 4, false)?;
        self.bind(&s.swap, 96.)?;
        unsafe {
            self.dc.BeginDraw();
            self.dc.Clear(Some(&color));
            self.dc.EndDraw(None, None)?;
            self.present(&s.swap)?;
            // 每边留一个采样像素，中间两个覆盖 Win32 窗口坐标范围。合成器按客户区裁剪。
            let mut m = windows_numerics::Matrix3x2::scale(16384., 16384.);
            m.M31 = -16384.;
            m.M32 = -16384.;
            s.visual.SetTransform2(&m)?;
            self.dcomp.Commit()?;
        }
        Ok(s)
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

    /// 局部重绘用：EndDraw 之后、呈现之前，把这一帧整幅存进 `last`（尺寸或 DPI 变了就重建）。
    /// 下一帧只重画脏区时先用它铺底，脏区以外与上一帧逐像素一致。
    pub fn keep_frame(&self, last: &mut Option<(ID2D1Bitmap1, f32)>) -> Result<()> {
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

    /// 局部重绘：在 BeginDraw 之前调用。用上一帧铺满当前后台缓冲，再把之后的绘制限制在 `dirty`（DIP）以内。
    /// 上一帧尺寸或 DPI 与当前目标不符时返回 false，调用方改画整帧。成功时须在 EndDraw 前调用 `PopLayer`。
    pub fn begin_dirty(&self, last: &Option<(ID2D1Bitmap1, f32)>, dirty: &[D2D_RECT_F]) -> Result<bool> {
        unsafe {
            let Some((frame, dpi)) = last else { return Ok(false) };
            let target: ID2D1Bitmap1 = self.dc.GetTarget()?.cast()?;
            let (mut x, mut y) = (0., 0.);
            self.dc.GetDpi(&mut x, &mut y);
            if frame.GetPixelSize() != target.GetPixelSize() || *dpi != x || dirty.is_empty() { return Ok(false) }
            target.CopyFromBitmap(None, frame, None)?;
            let factory = self.dc.GetFactory()?;
            let rects = dirty.iter().map(|r| factory.CreateRectangleGeometry(r).and_then(|g| g.cast::<ID2D1Geometry>()).map(Some)).collect::<Result<Vec<_>>>()?;
            let group: ID2D1Geometry = factory.CreateGeometryGroup(D2D1_FILL_MODE_WINDING, &rects)?.cast()?;
            self.dc.BeginDraw();
            let layer = D2D1_LAYER_PARAMETERS1 {
                contentBounds: D2D_RECT_F { left: -f32::MAX, top: -f32::MAX, right: f32::MAX, bottom: f32::MAX },
                geometricMask: std::mem::ManuallyDrop::new(Some(group)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_ALIASED,
                maskTransform: windows_numerics::Matrix3x2::identity(),
                opacity: 1.,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            self.dc.PushLayer(&layer, None::<&ID2D1Layer>);
            drop(std::mem::ManuallyDrop::into_inner(layer.geometricMask));
            Ok(true)
        }
    }

    /// 局部重绘的呈现：只把 `dirty`（像素）交给合成器更新，其余沿用上一帧。
    pub fn present_dirty(&self, swap: &IDXGISwapChain1, dirty: &[RECT]) -> Result<()> {
        unsafe {
            self.dc.SetTarget(None);
            let mut rects = dirty.to_vec();
            let params = DXGI_PRESENT_PARAMETERS { DirtyRectsCount: rects.len() as u32, pDirtyRects: rects.as_mut_ptr(), pScrollRect: std::ptr::null_mut(), pScrollOffset: std::ptr::null_mut() };
            swap.Present1(0, DXGI_PRESENT(0), &params).ok()
        }
    }

    /// EndDraw 之后调用：解绑并呈现交换链 `swap`（不等垂直同步）
    pub fn present(&self, swap: &IDXGISwapChain1) -> Result<()> {
        unsafe {
            self.dc.SetTarget(None);
            swap.Present(0, DXGI_PRESENT(0)).ok()
        }
    }

    /// 把整个画面（连同挂在它下面的动效图层）上下挪 `y` 像素（向上为负）：交给合成器，不重画。吸顶收起、滑出时用
    pub fn slide(&self, s: &Surface, y: f32) -> Result<()> {
        unsafe {
            s.visual.SetOffsetY2(y)?;
            self.dcomp.Commit()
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
    /// 再让 D2D 丢掉它缓存的资源，最后让 D3D 设备丢掉内部缓冲（D2D 放手之后它们才丢得掉），过一会儿再把进程堆里放掉的内存交回系统。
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
        let _ = self.compact.send(());
    }

    /// 一段按正弦来回的不透明度：在 1 和 `min` 之间，一个来回 `secs` 秒，从 1 开始
    fn wave(&self, min: f32, secs: f32) -> Result<IDCompositionEffectGroup> {
        unsafe {
            let group = self.dcomp.CreateEffectGroup()?;
            let wave = self.dcomp.CreateAnimation()?;
            wave.AddSinusoidal(0.0, (1.0 + min) / 2.0, (1.0 - min) / 2.0, 1.0 / secs, 90.0)?;
            group.SetOpacity(&wave)?;
            Ok(group)
        }
    }

    /// 内缘微光的呼吸：不透明度按正弦在 0 和 1 之间来回，一个来回 `secs` 秒，从 0 开始（平常只有主画面里那层静止的微光）
    fn glow_wave(&self, secs: f32) -> Result<IDCompositionEffectGroup> {
        unsafe {
            let group = self.dcomp.CreateEffectGroup()?;
            let wave = self.dcomp.CreateAnimation()?;
            wave.AddSinusoidal(0.0, 0.5, 0.5, 1.0 / secs, -90.0)?;
            group.SetOpacity(&wave)?;
            Ok(group)
        }
    }

    /// 建好放动效图层的容器（叠在主画面之上），以及各段交给系统合成器播放的动画；各块图由 `motion_art` 来画
    pub fn motion_new(&self, s: &Surface) -> Result<Motion> {
        unsafe {
            // 子图层画在父图层的内容之上：容器挂在主画面的图层下面，就叠在主画面上
            let container = self.dcomp.CreateVisual()?;
            s.visual.AddVisual(&container, false, None::<&IDCompositionVisual>)?;
            // 旋转：匀速转一圈，再从头重复
            let spin = self.dcomp.CreateRotateTransform()?;
            let turn = self.dcomp.CreateAnimation()?;
            turn.AddCubic(0.0, 0.0, 360.0 / SPIN_SECS, 0.0, 0.0)?;
            turn.AddRepeat(SPIN_SECS as f64, SPIN_SECS as f64)?;
            spin.SetAngle(&turn)?;
            // 微环：先放大（越来越慢）、同时变淡，扩散完了停在看不见的样子，等下一轮
            let spread = HALO_SPREAD * HALO_SECS;
            let d = HALO_TO - HALO_FROM;
            let grow = self.dcomp.CreateAnimation()?;
            grow.AddCubic(0.0, HALO_FROM, 2.0 * d / spread, -d / (spread * spread), 0.0)?;
            grow.AddCubic(spread as f64, HALO_TO, 0.0, 0.0, 0.0)?;
            grow.AddRepeat(HALO_SECS as f64, HALO_SECS as f64)?;
            let halo_scale = self.dcomp.CreateScaleTransform()?;
            halo_scale.SetScaleX(&grow)?;
            halo_scale.SetScaleY(&grow)?;
            let fade = self.dcomp.CreateAnimation()?;
            fade.AddCubic(0.0, HALO_ALPHA, -HALO_ALPHA / spread, 0.0, 0.0)?;
            fade.AddCubic(spread as f64, 0.0, 0.0, 0.0, 0.0)?;
            fade.AddRepeat(HALO_SECS as f64, HALO_SECS as f64)?;
            let halo_fade = self.dcomp.CreateEffectGroup()?;
            halo_fade.SetOpacity(&fade)?;
            let mut arts = HashMap::new();
            for art in Art::all() {
                arts.insert(art, self.swap_chain(1, 1)?);
            }
            Ok(Motion {
                container,
                arts,
                breathe: self.wave(BREATHE_MIN, BREATHE_SECS)?,
                glyph_breathe: self.wave(GLYPH_BREATHE_MIN, BREATHE_SECS)?,
                spin,
                halo_scale,
                halo_fade,
                glow_breathe: [self.glow_wave(CONFIRM_GLOW_SECS)?, self.glow_wave(DONE_GLOW_SECS)?],
                rail_clips: HashMap::new(),
                flows: HashMap::new(),
                beams: HashMap::new(),
                stretch: HashMap::new(),
                layers: Vec::new(),
                drawn: None,
                placed: None,
            })
        }
    }

    /// 把每种动效的图各画成一小块，同种的图层共用一块：`paint` 从画布左上角画起，画布按缩放 `scale` 换算 DIP。
    /// 主题（`dark`）和缩放都没变时什么都不做；缩放变了，按像素建的裁剪、拉长、流动和已经摆好的图层都作废，下一次摆时重建
    pub fn motion_art(&self, m: &mut Motion, dark: bool, scale: f32, paint: &dyn Fn(&ID2D1DeviceContext, Art)) -> Result<()> {
        if m.drawn == Some((dark, scale)) {
            return Ok(());
        }
        let px = |dip: f32| (dip * scale).ceil() as u32;
        for (art, swap) in &m.arts {
            let (w, h) = art.size();
            self.resize(swap, px(w), px(h))?;
            self.bind(swap, scale * 96.0)?;
            unsafe {
                self.dc.BeginDraw();
                self.dc.Clear(None);
                paint(&self.dc, *art);
                self.dc.EndDraw(None, None)?;
            }
            self.present(swap)?;
        }
        if m.drawn.is_none_or(|(_, before)| before != scale) {
            unsafe {
                for (_, v) in m.layers.drain(..) {
                    m.container.RemoveVisual(&v)?;
                }
                // 圆环的旋转中心、微环的放大中心都在图里画的圆心上
                m.spin.SetCenterX2(art_center(RING_ART, scale))?;
                m.spin.SetCenterY2(art_center(RING_ART, scale))?;
                m.halo_scale.SetCenterX2(art_center(HALO_ART, scale))?;
                m.halo_scale.SetCenterY2(art_center(HALO_ART, scale))?;
            }
            m.rail_clips.clear();
            m.flows.clear();
            m.beams.clear();
            m.stretch.clear();
            m.placed = None;
        }
        m.drawn = Some((dark, scale));
        Ok(())
    }

    /// 竖轨的裁剪：竖轨图那么宽、`h` 像素高
    fn rail_clip(&self, m: &mut Motion, h: f32, scale: f32) -> Result<IDCompositionRectangleClip> {
        if let Some(c) = m.rail_clips.get(&(h as u32)) {
            return Ok(c.clone());
        }
        unsafe {
            let c = self.dcomp.CreateRectangleClip()?;
            c.SetLeft2(0.0)?;
            c.SetTop2(0.0)?;
            c.SetRight2((RAIL_W * scale).ceil())?;
            c.SetBottom2(h)?;
            m.rail_clips.insert(h as u32, c.clone());
            Ok(c)
        }
    }

    /// 光段在 `h` 像素高的竖轨上的流动：从竖轨上方整段藏着，流到竖轨下方，两头慢中间快，再从头重复
    fn flow(&self, m: &mut Motion, h: f32) -> Result<IDCompositionAnimation> {
        if let Some(a) = m.flows.get(&(h as u32)) {
            return Ok(a.clone());
        }
        let (from, to) = (-FLOW_LEN * h, (1.0 + FLOW_PAST) * h);
        let (d, t) = (to - from, FLOW_SECS);
        unsafe {
            let a = self.dcomp.CreateAnimation()?;
            a.AddCubic(0.0, from, 0.0, 3.0 * d / (t * t), -2.0 * d / (t * t * t))?;
            a.AddRepeat(t as f64, t as f64)?;
            m.flows.insert(h as u32, a.clone());
            Ok(a)
        }
    }

    /// 把沿边 1 DIP 长的图拉成 `len` 像素长；`across` 为真时横着拉
    fn stretch(&self, m: &mut Motion, across: bool, len: f32, scale: f32) -> Result<IDCompositionScaleTransform> {
        let art = scale.ceil();
        let key = (len as u32, across, art as u32);
        if let Some(t) = m.stretch.get(&key) {
            return Ok(t.clone());
        }
        unsafe {
            let t = self.dcomp.CreateScaleTransform()?;
            t.SetScaleX2(if across { len / art } else { 1.0 })?;
            t.SetScaleY2(if across { 1.0 } else { len / art })?;
            m.stretch.insert(key, t.clone());
            Ok(t)
        }
    }

    /// 一段按段匀速变的动画：`pieces` 按周长量（见 `beam_pieces`），周长 `p` 像素走 `secs` 秒；取第 `end` 端，转完一圈从头重复
    fn piecewise(&self, p: f32, pieces: &[Piece], end: usize, secs: f32) -> Result<IDCompositionAnimation> {
        let speed = p / secs;
        unsafe {
            let a = self.dcomp.CreateAnimation()?;
            for (s, value, slope) in pieces {
                a.AddCubic((s / speed) as f64, value[end], slope[end] * speed, 0.0, 0.0)?;
            }
            a.AddRepeat(secs as f64, secs as f64)?;
            Ok(a)
        }
    }

    /// 外框流动的裁剪：色调 `tone`、`w`×`h` 像素的行，每段光一组，每组上右下左四条边各一个（裁剪按各条边自己的坐标）
    fn beam_clips(&self, m: &mut Motion, tone: Tone, w: f32, h: f32, scale: f32) -> Result<Vec<[IDCompositionRectangleClip; 4]>> {
        let key = (tone, w as u32, h as u32);
        if let Some(c) = m.beams.get(&key) {
            return Ok(c.clone());
        }
        let (n, frac, secs) = match tone {
            Tone::Confirm => (CONFIRM_BEAMS, CONFIRM_BEAM_LEN, CONFIRM_BEAM_SECS),
            Tone::Done => (DONE_BEAMS, DONE_BEAM_LEN, DONE_BEAM_SECS),
        };
        let thick = (BEAM_ART * scale).ceil();
        let mut out = Vec::new();
        for k in 0..n {
            let mut set = Vec::new();
            for side in SIDES {
                let (p, pieces) = beam_pieces(side, w, h, frac, k as f32 / n as f32);
                let (lo, hi) = (self.piecewise(p, &pieces, 0, secs)?, self.piecewise(p, &pieces, 1, secs)?);
                unsafe {
                    let clip = self.dcomp.CreateRectangleClip()?;
                    if side.across() {
                        clip.SetLeft(&lo)?;
                        clip.SetRight(&hi)?;
                        clip.SetTop2(0.0)?;
                        clip.SetBottom2(thick)?;
                    } else {
                        clip.SetTop(&lo)?;
                        clip.SetBottom(&hi)?;
                        clip.SetLeft2(0.0)?;
                        clip.SetRight2(thick)?;
                    }
                    set.push(clip);
                }
            }
            out.push(<[IDCompositionRectangleClip; 4]>::try_from(set).map_err(|_| Error::from(E_UNEXPECTED))?);
        }
        m.beams.insert(key, out.clone());
        Ok(out)
    }

    /// 一个新的动效图层，宽高按缩放 `scale` 换成像素；位置由调用方摆
    fn layer(&self, m: &mut Motion, spot: &Spot, scale: f32) -> Result<IDCompositionVisual> {
        let px = |dip: f32| (dip * scale).round();
        let (w, h) = (px(spot.w), px(spot.h));
        unsafe {
            let v = self.dcomp.CreateVisual()?;
            match spot.kind {
                SpotKind::Rail => {
                    v.SetContent(&m.arts[&Art::Rail])?;
                    v.SetEffect(&m.breathe)?;
                    v.SetClip(&self.rail_clip(m, h, scale)?)?;
                }
                SpotKind::Ring => {
                    v.SetContent(&m.arts[&Art::Ring])?;
                    v.SetTransform(&m.spin)?;
                }
                SpotKind::Diamond => {
                    v.SetContent(&m.arts[&Art::Diamond])?;
                    v.SetEffect(&m.glyph_breathe)?;
                }
                SpotKind::Halo => {
                    v.SetContent(&m.arts[&Art::Halo])?;
                    v.SetTransform(&m.halo_scale)?;
                    v.SetEffect(&m.halo_fade)?;
                }
                SpotKind::Flow(bar) => {
                    v.SetClip(&self.rail_clip(m, h, scale)?)?;
                    let seg = self.dcomp.CreateVisual()?;
                    seg.SetContent(&m.arts[&Art::Flow(bar)])?;
                    seg.SetOffsetY(&self.flow(m, h)?)?;
                    v.AddVisual(&seg, false, None::<&IDCompositionVisual>)?;
                }
                SpotKind::Frame(tone) => {
                    let thick = (BEAM_ART * scale).ceil();
                    for set in self.beam_clips(m, tone, w, h, scale)? {
                        for (side, clip) in SIDES.into_iter().zip(set) {
                            let edge = self.dcomp.CreateVisual()?;
                            let (x, y) = side_origin(side, w, h, thick);
                            edge.SetOffsetX2(x)?;
                            edge.SetOffsetY2(y)?;
                            edge.SetClip(&clip)?;
                            let strip = self.dcomp.CreateVisual()?;
                            strip.SetContent(&m.arts[&Art::Beam(tone, side)])?;
                            strip.SetTransform(&self.stretch(m, side.across(), if side.across() { w } else { h }, scale)?)?;
                            edge.AddVisual(&strip, false, None::<&IDCompositionVisual>)?;
                            v.AddVisual(&edge, false, None::<&IDCompositionVisual>)?;
                        }
                    }
                }
                SpotKind::Glow(tone) => {
                    let deep = (GLOW_HI_DEPTH * scale).ceil();
                    v.SetEffect(&m.glow_breathe[tone as usize])?;
                    for side in SIDES {
                        let strip = self.dcomp.CreateVisual()?;
                        strip.SetContent(&m.arts[&Art::Glow(tone, side)])?;
                        let (x, y) = side_origin(side, w, h, deep);
                        strip.SetOffsetX2(x)?;
                        strip.SetOffsetY2(y)?;
                        strip.SetTransform(&self.stretch(m, side.across(), if side.across() { w } else { h }, scale)?)?;
                        v.AddVisual(&strip, false, None::<&IDCompositionVisual>)?;
                    }
                }
            }
            Ok(v)
        }
    }

    /// 把动效图层摆到这一帧的位置 `spots` 上：同一序号上种类和像素宽高都相同的图层挪过去，不同的换成新的，多的撤掉、少的补上。
    /// 容器裁成列表区 `area`（上沿、下沿，窗口坐标 DIP），露出列表区的部分不显示；位置按缩放 `scale` 换成整像素。
    /// 按像素尺寸缓存的裁剪、拉长和流动只留这一帧的图层还在用的（拖窗口边改宽度时每个宽度一份，不留就一直攒着）。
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
                let same = m.layers.get(i).is_some_and(|(old, _)| old.kind == spot.kind && (px(old.w), px(old.h)) == (px(spot.w), px(spot.h)));
                if !same {
                    let v = self.layer(m, spot, scale)?;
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
        m.keep_used(scale);
        Ok(())
    }
}

impl Motion {
    /// 按像素尺寸缓存的裁剪、拉长和流动，只留摆着的图层还在用的那些尺寸（撤掉的图层自己还引用着的，随图层一起释放）
    fn keep_used(&mut self, scale: f32) {
        let px = |dip: f32| (dip * scale).round() as u32;
        let art = scale.ceil() as u32;
        let (mut beams, mut stretch, mut rails) = (HashSet::new(), HashSet::new(), HashSet::new());
        for (spot, _) in &self.layers {
            let (w, h) = (px(spot.w), px(spot.h));
            if let SpotKind::Frame(tone) = spot.kind {
                beams.insert((tone, w, h));
            }
            match spot.kind {
                SpotKind::Frame(_) | SpotKind::Glow(_) => {
                    stretch.insert((w, true, art));
                    stretch.insert((h, false, art));
                }
                SpotKind::Rail | SpotKind::Flow(_) => {
                    rails.insert(h);
                }
                SpotKind::Ring | SpotKind::Diamond | SpotKind::Halo => {}
            }
        }
        self.beams.retain(|key, _| beams.contains(key));
        self.stretch.retain(|key, _| stretch.contains(key));
        self.rail_clips.retain(|h, _| rails.contains(h));
        self.flows.retain(|h, _| rails.contains(h));
    }
}

/// 一块边长 `side` DIP 的图里画的圆心，在按缩放 `scale` 画成的像素图里的位置（两个方向一样）。
/// 图按像素向上取整，圆心不一定在像素图的正中
fn art_center(side: f32, scale: f32) -> f32 {
    side / 2.0 * scale
}

/// 一行（`w`×`h` 像素）的一条边那一窄条（厚 `thick` 像素）的左上角，在行里的位置
fn side_origin(side: Side, w: f32, h: f32, thick: f32) -> (f32, f32) {
    match side {
        Side::Top | Side::Left => (0.0, 0.0),
        Side::Right => (w - thick, 0.0),
        Side::Bottom => (0.0, h - thick),
    }
}

/// 按段匀速变的一段：起点（沿周长走过的像素）、两端在起点时的值、两端每走 1 像素变多少
type Piece = (f32, [f32; 2], [f32; 2]);

/// 外框上一段光在一条边上露出多少，随光段绕行怎么变。光段顺时针绕行（上边从左往右、右边从上往下、下边从右往左、左边从下往上），
/// 长度是周长的 `frac`，起步时已经走过周长的 `phase`。`s` 是从起步起沿周长走过的像素；露出的部分用这条边自己的坐标
/// （横边从左往右、竖边从上往下量）的两端表示，露不出来时缩成光段进入这条边的那一点。`w`、`h` 是行的宽高（像素）。
/// 返回周长和各段（见 `Piece`），各段按起点排好，第一段从 0 起；每段里两端随 `s` 匀速变
fn beam_pieces(side: Side, w: f32, h: f32, frac: f32, phase: f32) -> (f32, Vec<Piece>) {
    let p = 2.0 * (w + h);
    let len = frac * p;
    // 这条边在周长上从哪起、多长，沿边坐标和绕行方向同向没有
    let (a, n, forward) = match side {
        Side::Top => (0.0, w, true),
        Side::Right => (w, h, true),
        Side::Bottom => (w + h, w, false),
        Side::Left => (2.0 * w + h, h, false),
    };
    let shown = |s: f32| -> [f32; 2] {
        let start = (s + phase * p).rem_euclid(p);
        // 光段可能跨过周长的起点，所以前后各多看一圈；同一时刻最多一份落在这条边上
        for c in [start - p, start, start + p] {
            let (lo, hi) = (c.max(a), (c + len).min(a + n));
            if hi > lo {
                let (u0, u1) = (lo - a, hi - a);
                return if forward { [u0, u1] } else { [n - u1, n - u0] };
            }
        }
        let entry = if forward { 0.0 } else { n };
        [entry, entry]
    };
    // 光段的头、尾经过这条边的两端时，露出的部分换一种变法
    let mut cuts = vec![0.0, p];
    for e in [a - len, a, a + n - len, a + n] {
        cuts.push((e - phase * p).rem_euclid(p));
    }
    cuts.sort_by(f32::total_cmp);
    cuts.dedup_by(|x, y| (*x - *y).abs() < 1e-3);
    let mut pieces = Vec::new();
    for pair in cuts.windows(2) {
        let (s0, s1) = (pair[0], pair[1]);
        if s1 - s0 < 1e-3 {
            continue;
        }
        let mid = (s0 + s1) / 2.0;
        let d = ((s1 - s0) / 4.0).min(0.5);
        let (before, after, at) = (shown(mid - d), shown(mid + d), shown(mid));
        let slope = [((after[0] - before[0]) / (2.0 * d)).round(), ((after[1] - before[1]) / (2.0 * d)).round()];
        pieces.push((s0, [at[0] - slope[0] * (mid - s0), at[1] - slope[1] * (mid - s0)], slope));
    }
    (p, pieces)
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
            let drawn = Cell::new(0);
            let mut art = |dark: bool, scale: f32| {
                gfx.motion_art(m, dark, scale, &|_, _| drawn.set(drawn.get() + 1)).unwrap();
                drawn.get()
            };
            // 第一次每块都画；主题和缩放都没变时不再画；换了主题或缩放，每块各重画一次
            let n = Art::all().len();
            assert_eq!(art(true, 1.0), n);
            assert_eq!(art(true, 1.0), n);
            assert_eq!(art(false, 1.0), 2 * n);
            assert_eq!(art(false, 1.5), 3 * n);
            assert_eq!(art(false, 1.5), 3 * n);
        });
    }

    #[test]
    fn motion_layers_follow_the_spots_of_each_frame() {
        // 同一组动效图层先后摆到几帧的位置上，看图层的增减和复用
        with_motion(|gfx, m| {
            gfx.motion_art(m, true, 1.0, &|_, _| {}).unwrap();
            let rail = |y: f32| Spot { kind: SpotKind::Rail, x: 0.0, y, w: RAIL_W, h: ROW_H - HAIRLINE };
            let ring = |y: f32| Spot { kind: SpotKind::Ring, x: 12.0, y, w: RING_ART, h: RING_ART };
            let frame = |y: f32, w: f32| Spot { kind: SpotKind::Frame(Tone::Done), x: 0.0, y, w, h: ROW_H - HAIRLINE };
            let area = (70.0, 400.0);
            let placed = |m: &Motion| m.layers.iter().map(|(spot, _)| *spot).collect::<Vec<_>>();
            let visuals = |m: &Motion| m.layers.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>();

            let first = [rail(99.0), ring(191.0), frame(259.0, 580.0)];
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
            // 窗口变窄了：外框那块的宽变了，换成新图层；其余照旧
            let narrower = [scrolled[0], scrolled[1], frame(219.0, 480.0)];
            gfx.motion(m, &narrower, area, 1.0).unwrap();
            let after = visuals(m);
            assert_eq!(after[..2], before[..2]);
            assert_ne!(after[2], before[2]);
            // 一行从运行中变成待确认、最后一行不见了：种类不同的那个换成新图层，多的撤掉
            let changed = [narrower[0], rail(151.0)];
            gfx.motion(m, &changed, area, 1.0).unwrap();
            assert_eq!(placed(m), changed);
            assert_eq!(visuals(m)[0], before[0]);
            assert_ne!(visuals(m)[1], before[1]);
            // Orca 断开：一个都不留
            gfx.motion(m, &[], area, 1.0).unwrap();
            assert!(m.layers.is_empty());
        });
    }

    #[test]
    fn while_the_window_is_dragged_wider_only_the_sizes_on_screen_stay_cached() {
        with_motion(|gfx, m| {
            gfx.motion_art(m, true, 1.0, &|_, _| {}).unwrap();
            let h = ROW_H - HAIRLINE;
            let row = |w: f32| [Spot { kind: SpotKind::Frame(Tone::Confirm), x: 0.0, y: 100.0, w, h }, Spot { kind: SpotKind::Glow(Tone::Confirm), x: 0.0, y: 100.0, w, h }, Spot { kind: SpotKind::Rail, x: 0.0, y: 100.0, w: RAIL_W, h }];
            // 拖窗口边一像素一像素地变宽：每一帧外框、微光都换成新宽度的
            for w in 500..560 {
                gfx.motion(m, &row(w as f32), (70.0, 900.0), 1.0).unwrap();
            }
            // 缓存里只剩最后那个宽度（外框的一组裁剪，横竖两种拉长，竖轨的一个裁剪）
            assert_eq!(m.beams.keys().copied().collect::<Vec<_>>(), [(Tone::Confirm, 559, h as u32)]);
            let mut stretch = m.stretch.keys().copied().collect::<Vec<_>>();
            stretch.sort();
            assert_eq!(stretch, [(h as u32, false, 1), (559, true, 1)]);
            assert_eq!(m.rail_clips.len(), 1);
            // 都撤掉了：缓存也空了
            gfx.motion(m, &[], (70.0, 900.0), 1.0).unwrap();
            assert!(m.beams.is_empty() && m.stretch.is_empty() && m.rail_clips.is_empty() && m.flows.is_empty());
        });
    }

    #[test]
    fn the_ring_spins_and_the_halo_grows_around_the_circle_drawn_in_their_art_at_any_scale() {
        // 图里的圆心在 DIP 坐标的正中，按缩放画成像素；像素图向上取整，所以不总是像素图的正中（125% 时 13 DIP 的圆环图是 17 像素，圆心在 8.125）
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            assert_eq!(art_center(RING_ART, scale), RING_ART / 2.0 * scale);
            assert_eq!(art_center(HALO_ART, scale), HALO_ART / 2.0 * scale);
        }
        assert_ne!(art_center(RING_ART, 1.25), (RING_ART * 1.25).ceil() / 2.0);
    }

    /// 光段起点走到 `s` 时，`pieces` 给出的露出部分的两端
    fn shown_at(pieces: &[Piece], s: f32) -> [f32; 2] {
        let (start, value, slope) = pieces.iter().rev().find(|(start, ..)| *start <= s).unwrap();
        [value[0] + slope[0] * (s - start), value[1] + slope[1] * (s - start)]
    }

    #[test]
    fn a_frame_beam_always_shows_its_full_length_spread_over_the_four_sides_and_moves_clockwise() {
        for (w, h) in [(580.0, 71.0), (577.0, 35.0), (300.0, 71.0)] {
            for (frac, phase) in [(DONE_BEAM_LEN, 0.0), (CONFIRM_BEAM_LEN, 0.0), (CONFIRM_BEAM_LEN, 0.5)] {
                let sides = SIDES.map(|side| beam_pieces(side, w, h, frac, phase));
                let p = sides[0].0;
                let mut s = 0.0;
                while s < p {
                    let parts = sides.each_ref().map(|(_, pieces)| shown_at(pieces, s));
                    // 四条边上露出的加起来正好是一段光的长度，每条边上都在边内
                    let total: f32 = parts.iter().map(|[lo, hi]| hi - lo).sum();
                    assert!((total - frac * p).abs() < 0.05, "{w}×{h} 走到 {s}：露出 {total}，应为 {}", frac * p);
                    for ([lo, hi], side) in parts.iter().zip(SIDES) {
                        let n = if side.across() { w } else { h };
                        assert!(-0.01 <= *lo && lo <= hi && *hi <= n + 0.01, "{side:?} 露出 {lo}..{hi} 出了边");
                    }
                    s += 7.3;
                }
            }
        }
        // 刚起步（没有起步偏移）：光段从左上角沿上边往右走
        let (_, top) = beam_pieces(Side::Top, 580.0, 71.0, DONE_BEAM_LEN, 0.0);
        assert_eq!(shown_at(&top, 0.0), [0.0, DONE_BEAM_LEN * 2.0 * 651.0]);
        assert_eq!(shown_at(&top, 10.0)[0], 10.0);
    }
}
