//! 工作台炭橙配色。屏幕坐标和字体大小均使用 DIP。
use crate::gfx::Gfx;
use windows::Win32::Graphics::{Direct2D::{Common::*, *}, DirectWrite::*};
use windows::core::{Result, w, PCWSTR};
use windows_numerics::Vector2;

pub const BG: u32 = 0x1b1b19;
pub const PANEL: u32 = 0x151513;
pub const SURFACE: u32 = 0x252522;
pub const LINE: u32 = 0x40403b;
pub const TEXT: u32 = 0xeeeae3;
pub const MUTED: u32 = 0xb2afa6;
pub const ACCENT: u32 = 0xff9b67;
pub const QUESTION: u32 = 0x382a21;
pub const LINK: u32 = 0x96caff;
pub const POS: u32 = 0x97e1b1;
pub const NEG: u32 = 0xff9995;
pub const PLUS: u32 = 0x19362a;
pub const MINUS: u32 = 0x412627;
pub const SELECT: u32 = 0x325578;
pub const TRACK: u32 = 0x716e67;
pub const CODE: u32 = 0x131311;
pub const HEADER: f32 = 48.;
pub const FOOT: f32 = 32.;
pub const NAV: f32 = 248.;

pub fn color(rgb: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: (rgb >> 16) as f32 / 255., g: ((rgb >> 8) & 255) as f32 / 255., b: (rgb & 255) as f32 / 255., a: 1. }
}

pub struct Fonts {
    pub dw: IDWriteFactory,
    pub body: IDWriteTextFormat,
    pub bold: IDWriteTextFormat,
    pub title: IDWriteTextFormat,
    pub mono: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub tools: [IDWriteTextLayout;3],
}

impl Fonts {
    pub fn new() -> Result<Self> {
        unsafe {
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let make = |name: PCWSTR, size: f32, bold: bool| -> Result<IDWriteTextFormat> {
                let weight = if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
                let fmt = dw.CreateTextFormat(name, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("zh-CN"))?;
                fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, (size * 1.55).ceil(), (size * 1.14).ceil())?;
                Ok(fmt)
            };
            let family = w!("Microsoft YaHei UI");
            let mut set = None;
            dw.GetSystemFontCollection(&mut set, false)?;
            let (mut index, mut exists) = (0, Default::default());
            let mono = w!("Cascadia Mono");
            if let Some(s) = set { s.FindFamilyName(mono, &mut index, &mut exists)?; }
            let small=make(family,12.,false)?;
            let button = |s: &str| dw.CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(),&small,34.,23.);
            let tools=[button("复制")?,button("展开")?,button("收起")?];
            Ok(Self {
                body: make(family, 14., false)?, bold: make(family, 13., true)?, title: make(family, 17., true)?,
                small,tools,mono: make(if exists.as_bool() { mono } else { w!("Consolas") }, 14., false)?, dw,
            })
        }
    }
}

pub struct Paint<'a> {
    pub gfx: &'a Gfx,
    pub fonts: &'a Fonts,
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

impl Paint<'_> {
    pub fn fill(&self, x: f32, y: f32, w: f32, h: f32, rgb: u32) {
        unsafe {
            self.gfx.brush.SetColor(&color(rgb));
            self.gfx.dc.FillRectangle(&rect(x,y,w,h), &self.gfx.brush);
        }
    }

    pub fn label(&self, x: f32, y: f32, w: f32, text: &str, fmt: &IDWriteTextFormat, rgb: u32) {
        if w <= 0. { return }
        let wide: Vec<_> = text.encode_utf16().collect();
        unsafe {
            self.gfx.brush.SetColor(&color(rgb));
            self.gfx.dc.DrawText(&wide, fmt, &rect(x, y, w, 23.), &self.gfx.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    pub fn layout(&self, x: f32, y: f32, text: &IDWriteTextLayout, rgb: u32) {
        unsafe {
            self.gfx.brush.SetColor(&color(rgb));
            self.gfx.dc.DrawTextLayout(Vector2 { X: x, Y: y }, text, &self.gfx.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
    }
}
