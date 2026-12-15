//! 工作台炭橙配色。屏幕坐标和字体大小均使用 DIP。
use crate::gfx::Gfx;
use windows::Win32::Graphics::{Direct2D::{Common::*, *}, DirectWrite::*};
use windows::core::{Result, w, PCWSTR};
use windows_numerics::Vector2;

mod palette;
pub use palette::{PAL,Theme,blend,bgr,settings_path,THEME_CHANGED};

pub use crate::tokens::Agent;
impl Agent {
    pub const ALL:[Self;3]=[Self::Codex,Self::Claude,Self::Gemini];
    pub const fn name(self)->&'static str { match self { Self::Codex=>"Codex",Self::Claude=>"Claude",Self::Gemini=>"Gemini" } }
    pub fn tone(self)->u32 { PAL.agents[self as usize] }
}

#[derive(Clone,Copy)]
pub struct Metrics {
    pub small:f32,pub action:f32,pub project:f32,pub body:f32,
    pub row:f32,pub compact:f32,pub item:f32,pub tree:f32,pub tabs:f32,pub footer:f32,
    pub gap:f32,pub control:f32,pub margin:f32,
}
pub const METRICS:Metrics=Metrics { small:12.,action:13.,project:14.,body:15.,row:36.,compact:32.,item:70.,tree:54.,tabs:38.,footer:80.,gap:4.,control:30.,margin:16. };
impl Metrics {
    pub fn for_size(large:bool)->Self {
        if !large { return METRICS }
        Self { small:13.,action:14.,project:16.,body:17.,row:40.,compact:36.,item:76.,tree:60.,tabs:40.,control:32.,..METRICS }
    }
    pub fn diff_row(self)->f32 { (self.project*1.55).ceil()+2. }
}
thread_local! { pub static SIZE:std::cell::Cell<Metrics>=const {std::cell::Cell::new(METRICS)}; }

pub const HEADER: f32 = 72.;
pub const FOOT: f32 = 32.;
pub const NAV: f32 = 248.;

pub fn round_window(hwnd:windows::Win32::Foundation::HWND,w:i32,h:i32,scale:f32) {
    use windows::Win32::Graphics::Gdi::*;
    let d=(16.*scale) as i32;
    unsafe {
        let region=CreateRoundRectRgn(0,0,w+1,h+1,d,d);
        if !region.is_invalid() && SetWindowRgn(hwnd,Some(region),true)==0 { let _=DeleteObject(region.into()); }
    }
}

pub fn color(rgb: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: (rgb >> 16) as f32 / 255., g: ((rgb >> 8) & 255) as f32 / 255., b: (rgb & 255) as f32 / 255., a: 1. }
}

pub struct Fonts {
    pub metrics:Metrics,
    pub dw: IDWriteFactory,
    pub body: IDWriteTextFormat,
    pub bold: IDWriteTextFormat,
    pub project: IDWriteTextFormat,
    pub title: IDWriteTextFormat,
    pub subtitle:IDWriteTextFormat,
    pub mono_face:PCWSTR,
    pub mono: IDWriteTextFormat,
    pub diff: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub single: IDWriteTextFormat,
    pub caption: IDWriteTextFormat,
    pub action: IDWriteTextFormat,
    pub icons: IDWriteTextFormat,
    pub tools: [IDWriteTextLayout;3],
}

impl Fonts {
    pub fn new() -> Result<Self> { Self::from_metrics(SIZE.get()) }
    pub fn from_metrics(m:Metrics) -> Result<Self> {
        unsafe {
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let custom=crate::fonts::collection(&dw);
            let make = |name: PCWSTR, size: f32, bold: bool| -> Result<IDWriteTextFormat> {
                let weight = if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
                let collection=if name==crate::fonts::FAMILY { custom.as_ref() } else { None };
                let fmt = dw.CreateTextFormat(name, collection, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("zh-CN"))?;
                fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, (size * 1.55).ceil(), (size * 1.14).ceil())?;
                Ok(fmt)
            };
            let family=if custom.is_some() { crate::fonts::FAMILY } else { w!("Microsoft YaHei UI") };
            let diff=make(family,m.project,false)?;
            diff.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let small=make(family,m.small,false)?;
            let project=make(family,m.project,true)?;
            project.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let trim=DWRITE_TRIMMING { granularity:DWRITE_TRIMMING_GRANULARITY_CHARACTER,delimiter:0,delimiterCount:0 };
            let sign=dw.CreateEllipsisTrimmingSign(&project)?;
            project.SetTrimming(&trim,&sign)?;
            // 按钮使用独立的单行格式，正文的对齐与换行不受影响。
            let centered=|fmt:IDWriteTextFormat|->Result<IDWriteTextFormat> {
                fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let sign=dw.CreateEllipsisTrimmingSign(&fmt)?;
                fmt.SetTrimming(&trim,&sign)?;
                Ok(fmt)
            };
            let single=centered(make(family,m.small,false)?)?;
            single.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let caption=centered(make(family,m.small,false)?)?;
            let action=centered(make(family,m.action,true)?)?;
            let icons=centered(make(w!("Segoe MDL2 Assets"),15.,false)?)?;
            let button = |s: &str| dw.CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(),&caption,43.,24.);
            let tools=[button("复制")?,button("展开")?,button("收起")?];
            Ok(Self {
                metrics:m,project,subtitle:make(family,m.body+1.,true)?,mono_face:if custom.is_some() { family } else { w!("Consolas") },
                body: make(family, m.body, false)?, bold: make(family, m.action, true)?, title: make(family, m.body+3., true)?,
                caption,action,icons,single,
                small,diff,tools,mono: make(if custom.is_some() { family } else { w!("Consolas") }, m.project, false)?, dw,
            })
        }
    }
}

pub struct Paint<'a> {
    pub press:Option<([f32;4],f32)>,
    pub gfx: &'a Gfx,
    pub fonts: &'a Fonts,
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

impl Paint<'_> {
    fn depression(&self,b:D2D_RECT_F)->f32 {
        if let Some(([x,y,w,h],depth))=self.press && b.left>=x-1. && b.top>=y-1.
            && b.right<=x+w+1. && b.bottom<=y+h+1. { depth } else { 0. }
    }
    pub fn context_ring(&self,x:f32,y:f32,value:Option<u64>) {
        self.round(x-8.,y-8.,16.,16.,8.,PAL.track);
        self.round(x-6.,y-6.,12.,12.,6.,PAL.surface);
        let Some(n)=value.filter(|n|*n>0) else { return };
        let angle=std::f32::consts::TAU*(n.min(100) as f32/100.);
        let steps=(angle*5.).ceil() as usize;
        let point=|i:usize|{
            let (sin,cos)=(angle*i as f32/steps as f32).sin_cos();
            Vector2 { X:x+7.*sin,Y:y-7.*cos }
        };
        unsafe {
            self.gfx.brush.SetColor(&color(if n>=90 { PAL.accent } else { PAL.link }));
            for i in 0..steps { self.gfx.dc.DrawLine(point(i),point(i+1),&self.gfx.brush,2.,None); }
        }
    }

    pub fn round(&self,x:f32,y:f32,w:f32,h:f32,r:f32,rgb:u32) {
        if w<=0. || h<=0. { return }
        let t=self.depression(rect(x,y,w,h));
        let (x,y,w,h)=(x+t,y+2.*t,w-2.*t,h-2.*t);
        let r=r.min(w*0.5).min(h*0.5);
        unsafe {
            self.gfx.brush.SetColor(&color(rgb));
            self.gfx.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect:rect(x,y,w,h),radiusX:r,radiusY:r },&self.gfx.brush);
        }
    }

    pub fn button(&self,x:f32,y:f32,w:f32,h:f32,active:bool) {
        self.round(x,y,w,h,6.,if active { PAL.muted } else { PAL.edge });
        self.round(x+1.,y+1.,w-2.,h-2.,5.,if active { PAL.hover } else { PAL.surface });
    }

    pub fn field(&self,x:f32,y:f32,w:f32,h:f32,focused:bool) {
        self.round(x,y,w,h,7.,if focused { PAL.accent_line } else { PAL.edge });
        self.round(x+1.,y+1.,w-2.,h-2.,6.,PAL.draft);
    }

    pub fn veil(&self,x:f32,y:f32,w:f32,h:f32,r:f32,tone:u32,opacity:f32) {
        if opacity<=0. { return }
        unsafe { self.gfx.brush.SetOpacity(opacity.min(1.)); }
        self.round(x,y,w,h,r,tone);
        unsafe { self.gfx.brush.SetOpacity(1.); }
    }

    pub fn chevron(&self,x:f32,y:f32,t:f32,tone:u32) {
        let (sin,cos)=(t*std::f32::consts::FRAC_PI_2).sin_cos();
        let at=|u:f32,v:f32|Vector2 { X:x+u*cos-v*sin,Y:y+u*sin+v*cos };
        unsafe {
            self.gfx.brush.SetColor(&color(tone));
            for dy in [-4.,4.] { self.gfx.dc.DrawLine(at(-2.,dy),at(2.,0.),&self.gfx.brush,1.6,None); }
        }
    }

    pub fn fill(&self, x: f32, y: f32, w: f32, h: f32, rgb: u32) {
        unsafe {
            self.gfx.brush.SetColor(&color(rgb));
            self.gfx.dc.FillRectangle(&rect(x,y,w,h), &self.gfx.brush);
        }
    }

    pub fn label(&self, x: f32, y: f32, w: f32, text: &str, fmt: &IDWriteTextFormat, rgb: u32) {
        self.paragraph(rect(x,y,w,(unsafe { fmt.GetFontSize() }*1.55).ceil().max(23.)),text,fmt,rgb);
    }

    pub fn paragraph(&self,mut bounds:D2D_RECT_F,text:&str,fmt:&IDWriteTextFormat,rgb:u32) {
        if bounds.right<=bounds.left || bounds.bottom<=bounds.top { return }
        let shift=2.*self.depression(bounds);
        bounds.top+=shift;
        bounds.bottom+=shift;
        let wide: Vec<_> = text.encode_utf16().collect();
        unsafe {
            self.gfx.brush.SetColor(&color(rgb));
            self.gfx.dc.DrawText(&wide,fmt,&bounds,&self.gfx.brush,D2D1_DRAW_TEXT_OPTIONS_CLIP,DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    pub fn layout(&self, x: f32, y: f32, text: &IDWriteTextLayout, rgb: u32) {
        unsafe {
            self.gfx.brush.SetColor(&color(rgb));
            self.gfx.dc.DrawTextLayout(Vector2 { X: x, Y: y }, text, &self.gfx.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
    }
}

#[test]
fn themes_meet_text_button_diff_and_agent_contrast() {
    fn luminance(rgb:u32)->f64 {
        let channel=|shift:u32|{
            let x=((rgb>>shift)&255) as f64/255.;
            if x<=0.04045 { x/12.92 } else { ((x+0.055)/1.055).powf(2.4) }
        };
        channel(16)*0.2126+channel(8)*0.7152+channel(0)*0.0722
    }
    for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
        assert_eq!(Theme::parse(theme.key()),theme);
        let p=theme.palette();
        let check=|a,b,min|{
            let (x,y)=(luminance(a),luminance(b));
            let ratio=(x.max(y)+0.05)/(x.min(y)+0.05);
            assert!(ratio>=min,"{theme:?} {a:06X}/{b:06X} = {ratio}");
        };
        check(p.menu_hover,p.popup,1.5);
        check(p.text,p.menu_hover,4.5);
        check(p.neg,p.menu_hover,4.5);
        for bg in [p.bg,p.panel,p.surface,p.popup] {
            for fg in [p.text,p.muted,p.link,p.accent,p.gold,p.pos,p.neg].into_iter().chain(p.agents) { check(fg,bg,4.5); }
        }
        for bg in [p.draft,p.code,p.output,p.bubble[0],p.select,p.hover,p.plus,p.minus] { check(p.text,bg,4.5); }
        for (fg,bg) in [(p.inline[2],p.inline[0]),(p.path[2],p.path[0]),(p.pos,p.plus),(p.neg,p.minus),(p.panel,p.accent),(p.bg,p.accent)] { check(fg,bg,4.5); }
        assert_eq!(p.light,theme==Theme::Paper);
        if p.light {
            check(p.edge,p.draft,3.);
            assert!(luminance(p.agents[0])<0.15 && luminance(p.code)>0.8);
            assert!(luminance(p.plus)>0.7 && luminance(p.minus)>0.7);
        } else { assert_eq!(p.agents,[0xf3f7ff,0xd97757,0xa78bfa]); }
    }
}

#[test]
fn both_sizes_rebuild_measured_text_within_rows_and_controls() {
    for large in [false,true] {
        let m=Metrics::for_size(large);
        let f=Fonts::from_metrics(m).unwrap();
        unsafe {
            assert_eq!(f.body.GetFontSize(),if large { 17. } else { 15. });
            for (fmt,label,width,height) in [(&f.action,"停止并改发",96.,m.control),(&f.project,"任务进度",78.,m.compact),
                (&f.diff,"+ let n = 1",180.,m.diff_row()-2.),(&f.caption,"Gemini",60.,24.),(&f.single,"工作树",76.,23.)] {
                let layout=f.dw.CreateTextLayout(&label.encode_utf16().collect::<Vec<_>>(),fmt,width,height).unwrap();
                let mut text=DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut text).unwrap();
                assert!(text.lineCount==1 && text.width<=width && text.height<=height,"{label} {large}");
            }
        }
    }
}

#[test]
fn control_text_stays_centered_on_one_line_without_moving_body_text() {
    let f=Fonts::new().unwrap();
    unsafe {
        for (text,fmt,w,h) in [("±",&f.action,28.,28.),
            ("确认关闭",&f.caption,72.,30.),("＋ Claude",&f.action,102.,32.),("停止并改发",&f.action,96.,34.),("\u{e72e}",&f.icons,45.,24.)] {
            let layout=f.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),fmt,w,h).unwrap();
            let mut metrics=DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics).unwrap();
            assert_eq!(metrics.lineCount,1);
            assert!((metrics.left*2.+metrics.width-w).abs()<0.1,"{text}");
            assert!((metrics.top*2.+metrics.height-h).abs()<0.1,"{text}");
            assert!(metrics.width<w && metrics.height<=h);
        }
        assert_eq!(f.small.GetTextAlignment(),DWRITE_TEXT_ALIGNMENT_LEADING);
        assert_eq!(f.body.GetWordWrapping(),DWRITE_WORD_WRAPPING_WRAP);
    }
}
