//! 工作台炭橙配色。屏幕坐标和字体大小均使用 DIP。
use crate::gfx::Gfx;
use windows::Win32::Graphics::{Direct2D::{Common::*, *}, DirectWrite::*};
use windows::core::{Result, w, PCWSTR};
use windows_numerics::Vector2;

mod palette;
#[cfg(test)]
pub(crate) use palette::contrast;
pub use palette::{PAL,Theme,blend,bgr,hint_color,settings_path,THEME_CHANGED};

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
// 正文阅读字体。true 为「阅读双字体」：自然语言正文与标题用系统比例字体，代码仍用等宽；false 为纯等宽。
thread_local! { pub static PROSE:std::cell::Cell<bool>=const {std::cell::Cell::new(true)}; }

/// 中文正文约 1.65 倍，代码和纯等宽保留原行距。
pub const PROSE_LINE:f32=1.65;
/// 比例字体首选族名，Windows 10 等缺少可变字体时退回 Segoe UI。
pub const PROSE_FACE:PCWSTR=w!("Segoe UI Variable Text");
pub const PROSE_FALLBACK_FACE:PCWSTR=w!("Segoe UI");
/// 中文显式映射到雅黑 UI，再接系统回退。
pub const PROSE_CJK:PCWSTR=w!("Microsoft YaHei UI");

pub const HEADER: f32 = 72.;
pub const FOOT: f32 = 32.;
pub const NAV: f32 = 248.;

/// Windows 11 由系统画抗锯齿圆角；旧系统不支持该属性时才退回区域裁剪。
pub fn round_window(hwnd:windows::Win32::Foundation::HWND,w:i32,h:i32,scale:f32) {
    use windows::Win32::Graphics::{Dwm::*,Gdi::*};
    let d=(16.*scale) as i32;
    unsafe {
        let pref=DWMWCP_ROUND;
        if DwmSetWindowAttribute(hwnd,DWMWA_WINDOW_CORNER_PREFERENCE,(&pref as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),std::mem::size_of_val(&pref) as u32).is_ok() {
            SetWindowRgn(hwnd,None,true);
            return
        }
        let region=CreateRoundRectRgn(0,0,w+1,h+1,d,d);
        if !region.is_invalid() && SetWindowRgn(hwnd,Some(region),true)==0 { let _=DeleteObject(region.into()); }
    }
}

/// 预估一行文字的宽度，用于固定宽控件留位。等宽字体半角约 0.6 em、全角两格；比例字体里大写字母和 m、w 更宽，按 0.78 em 留足。
pub fn mono_width(text:&str,size:f32)->f32 {
    text.chars().map(|c|match c { 'A'..='Z'|'m'|'w' if PROSE.get()=>0.78,c if (c as u32)<0x1100=>0.6,_=>1.2 }).sum::<f32>()*size
}

pub fn color(rgb: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: (rgb >> 16) as f32 / 255., g: ((rgb >> 8) & 255) as f32 / 255., b: (rgb & 255) as f32 / 255., a: 1. }
}

pub struct Fonts {
    /// 每套字体一个编号。字号、阅读样式或绘图设备变化都会换一套，排好的文字据此判断要不要重排。
    pub id:u32,
    pub metrics:Metrics,
    pub dw: IDWriteFactory,
    pub body: IDWriteTextFormat,
    pub bold: IDWriteTextFormat,
    pub project: IDWriteTextFormat,
    pub mono_face:PCWSTR,
    pub mono: IDWriteTextFormat,
    pub diff: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub single: IDWriteTextFormat,
    /// 单行、左对齐、超宽时以省略号收尾。正文同字号与加粗各一份。
    pub single_body: IDWriteTextFormat,
    pub single_bold: IDWriteTextFormat,
    pub caption: IDWriteTextFormat,
    pub action: IDWriteTextFormat,
    pub icons: IDWriteTextFormat,
    pub tools: [IDWriteTextLayout;3],
    /// 工具行「复制 / 展开 / 收起」按钮宽度，按当前字号与语言实测，不低于 43。
    pub tool_width: f32,
    /// 正文阅读区专用：纯等宽时就是 body / title / subtitle 的副本，阅读双字体时为比例字体。
    pub prose_on:bool,
    pub prose: IDWriteTextFormat,
    pub h1: IDWriteTextFormat,
    pub h2: IDWriteTextFormat,
    pub h3: IDWriteTextFormat,
}

fn system_has(dw:&IDWriteFactory,name:PCWSTR)->bool {
    let mut found=windows::core::BOOL(0);
    let mut index=0;
    unsafe {
        let mut system=None;
        dw.GetSystemFontCollection(&mut system,false).is_ok() && system.is_some_and(|c|c.FindFamilyName(name,&mut index,&mut found).is_ok() && found.as_bool())
    }
}

/// 中日韩区段固定回退到雅黑 UI，其余交给系统回退。系统不支持自定义回退时返回 None，由系统默认回退处理。
fn cjk_fallback(dw:&IDWriteFactory)->Option<IDWriteFontFallback> {
    use windows::core::Interface;
    let factory:IDWriteFactory2=dw.cast().ok()?;
    unsafe {
        let builder=factory.CreateFontFallbackBuilder().ok()?;
        let ranges=[(0x2E80,0x2FDF),(0x3000,0x303F),(0x3040,0x30FF),(0x3100,0x312F),(0x3190,0x31FF),(0x3200,0x33FF),(0x3400,0x4DBF),(0x4E00,0x9FFF),
            (0xF900,0xFAFF),(0xFE30,0xFE4F),(0xFF00,0xFFEF),(0x20000,0x2FA1F)].map(|(first,last)|DWRITE_UNICODE_RANGE { first,last });
        builder.AddMapping(&ranges,&[PROSE_CJK.0],None,w!("zh-CN"),PCWSTR::null(),1.).ok()?;
        builder.AddMappings(&factory.GetSystemFontFallback().ok()?).ok()?;
        builder.CreateFontFallback().ok()
    }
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
            let prose_on=PROSE.get();
            let face=if system_has(&dw,PROSE_FACE) { PROSE_FACE } else { PROSE_FALLBACK_FACE };
            let fallback=cjk_fallback(&dw);
            let natural=|fmt:&IDWriteTextFormat|->Result<()> {
                if let Some(fb)=&fallback && let Ok(one)=windows::core::Interface::cast::<IDWriteTextFormat1>(fmt) { one.SetFontFallback(fb)?; }
                Ok(())
            };
            // 界面文字：双字体时用比例字体，中文不再按等宽格子拉开；纯等宽时与正文一致。行高相同，布局不变。
            let ui=|size:f32,bold:bool|->Result<IDWriteTextFormat> {
                if !prose_on { return make(family,size,bold) }
                let weight=if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
                let fmt=dw.CreateTextFormat(face,None,weight,DWRITE_FONT_STYLE_NORMAL,DWRITE_FONT_STRETCH_NORMAL,size,w!("zh-CN"))?;
                fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM,(size*1.55).ceil(),(size*1.14).ceil())?;
                natural(&fmt)?;
                Ok(fmt)
            };
            let diff=make(family,m.project,false)?;
            diff.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let small=ui(m.small,false)?;
            let project=ui(m.project,true)?;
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
            let single=centered(ui(m.small,false)?)?;
            single.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let single_body=centered(ui(m.body,false)?)?;
            single_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let single_bold=centered(ui(m.action,true)?)?;
            single_bold.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let caption=centered(ui(m.small,false)?)?;
            let action=centered(ui(m.action,true)?)?;
            let icons=centered(make(icon_face(&dw),15.,false)?)?;
            let names=[crate::language::tr("复制","Copy"),crate::language::tr("展开","Expand"),crate::language::tr("收起","Fold")];
            let mut tool_width=43f32;
            for s in names {
                let mut m=DWRITE_TEXT_METRICS::default();
                dw.CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(),&caption,4096.,24.)?.GetMetrics(&mut m)?;
                tool_width=tool_width.max((m.widthIncludingTrailingWhitespace+12.).ceil());
            }
            let button = |s: &str| dw.CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(),&caption,tool_width,24.);
            let tools=[button(names[0])?,button(names[1])?,button(names[2])?];
            let (prose,h1,h2,h3)=if prose_on {
                let make=|size:f32,weight:DWRITE_FONT_WEIGHT,line:f32|->Result<IDWriteTextFormat> {
                    let fmt=dw.CreateTextFormat(face,None,weight,DWRITE_FONT_STYLE_NORMAL,DWRITE_FONT_STRETCH_NORMAL,size,w!("zh-CN"))?;
                    // 统一行距：基线取行高的 0.8，中英文混排时行与行等距。
                    fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM,(size*line).ceil(),(size*line*0.8).ceil())?;
                    natural(&fmt)?;
                    Ok(fmt)
                };
                // 一 / 二 / 三级标题：字号与字重逐级拉开，标题行距收紧到 1.4。
                (make(m.body,DWRITE_FONT_WEIGHT_NORMAL,PROSE_LINE)?,make(m.body+9.,DWRITE_FONT_WEIGHT_BOLD,1.4)?,
                    make(m.body+5.,DWRITE_FONT_WEIGHT_SEMI_BOLD,1.4)?,make(m.body+2.,DWRITE_FONT_WEIGHT_SEMI_BOLD,1.5)?)
            } else { (make(family,m.body,false)?,make(family,m.body+3.,true)?,make(family,m.body+1.,true)?,make(family,m.body,false)?) };
            Ok(Self {
                id:{ static NEXT:std::sync::atomic::AtomicU32=std::sync::atomic::AtomicU32::new(1); NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed) },
                prose_on,prose,h1,h2,h3,
                metrics:m,project,mono_face:if custom.is_some() { family } else { w!("Consolas") },
                body: ui(m.body, false)?, bold: ui(m.action, true)?,
                caption,action,icons,single,single_body,single_bold,
                small,diff,tools,tool_width,mono: make(if custom.is_some() { family } else { w!("Consolas") }, m.project, false)?, dw,
            })
        }
    }
}

impl Fonts {
    /// 一行字排出来的实际宽度。
    pub fn width(&self,text:&str,fmt:&IDWriteTextFormat)->f32 {
        let mut m=DWRITE_TEXT_METRICS::default();
        unsafe { self.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),fmt,10000.,100.).and_then(|l|l.GetMetrics(&mut m)) }.map_or(0.,|_|m.widthIncludingTrailingWhitespace.ceil())
    }
}

/// Windows 11 自带 Segoe Fluent Icons，码位与 MDL2 兼容；旧系统退回 MDL2。
pub fn icon_face(dw:&IDWriteFactory)->PCWSTR {
    let mut found=windows::core::BOOL(0);
    let mut index=0;
    let fluent=unsafe {
        let mut system=None;
        dw.GetSystemFontCollection(&mut system,false).is_ok() && system.is_some_and(|c|c.FindFamilyName(w!("Segoe Fluent Icons"),&mut index,&mut found).is_ok() && found.as_bool())
    };
    if fluent { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") }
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
    /// 正按在这块区域上时陷下去多少，没按时为 0。
    pub fn depression(&self,b:D2D_RECT_F)->f32 {
        if let Some(([x,y,w,h],depth))=self.press && b.left>=x-1. && b.top>=y-1.
            && b.right<=x+w+1. && b.bottom<=y+h+1. { depth } else { 0. }
    }
    /// 细环轨道用描边画，不再叠一块与按钮底色不一致的实心内圈；弧线密分段并补圆头，避免折角锯齿。
    pub fn context_ring(&self,x:f32,y:f32,value:Option<u64>) {
        let ellipse=|r:f32|D2D1_ELLIPSE { point:Vector2 { X:x,Y:y },radiusX:r,radiusY:r };
        unsafe {
            self.gfx.brush.SetColor(&color(PAL.track));
            self.gfx.dc.DrawEllipse(&ellipse(7.),&self.gfx.brush,2.,None);
        }
        let Some(n)=value.filter(|n|*n>0) else { return };
        let angle=std::f32::consts::TAU*(n.min(100) as f32/100.);
        let steps=((angle*14.).ceil() as usize).max(2);
        let point=|i:usize|{
            let (sin,cos)=(angle*i as f32/steps as f32).sin_cos();
            Vector2 { X:x+7.*sin,Y:y-7.*cos }
        };
        unsafe {
            self.gfx.brush.SetColor(&color(if n>=90 { PAL.accent } else { PAL.link }));
            for i in 0..steps { self.gfx.dc.DrawLine(point(i),point(i+1),&self.gfx.brush,2.,None); }
            for end in [point(0),point(steps)] {
                self.gfx.dc.FillEllipse(&D2D1_ELLIPSE { point:end,radiusX:1.,radiusY:1. },&self.gfx.brush);
            }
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

    /// 悬停提示和浮层：1 px 外框加弹层底色，浅色主题下也不融进背景。
    pub fn bubble(&self,x:f32,y:f32,w:f32,h:f32,r:f32) {
        self.round(x,y,w,h,r,PAL.frame);
        self.round(x+1.,y+1.,w-2.,h-2.,(r-1.).max(0.),PAL.popup);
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

    /// 右边缘对齐到 `edge` 的一行字，最多占 `room` 宽，返回实际占的宽度。
    pub fn line_end(&self,edge:f32,y:f32,room:f32,text:&str,fmt:&IDWriteTextFormat,rgb:u32)->f32 {
        let w=(self.fonts.width(text,fmt)+1.).min(room);
        self.line(edge-w,y,w,text,fmt,rgb);
        w
    }

    /// 单行标签：不换行，超宽以省略号收尾。fmt 应是 single 系列格式。
    pub fn line(&self,x:f32,y:f32,w:f32,text:&str,fmt:&IDWriteTextFormat,rgb:u32) {
        self.paragraph(rect(x,y,w.max(0.),(unsafe { fmt.GetFontSize() }*1.55).ceil().max(23.)),text,fmt,rgb);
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
        // 悬停提示、浮窗和启动页卡片的外框要和底色、弹层都分得开；轨道一眼可辨；拒绝按钮的白字可读。
        for bg in [p.bg,p.panel,p.popup,p.surface] { check(p.frame,bg,if p.light { 3. } else { 1.8 }); }
        for bg in [p.bg,p.panel,p.surface] { check(p.track,bg,3.); }
        check(0xffffff,p.danger,4.5);
        check(p.panel,blend(p.accent,if p.light { p.shade } else { p.text },0.16),if p.light { 4.5 } else { 3. });
        assert_eq!(p.light,theme==Theme::Paper);
        // 输入框占位提示按实际绘制色计算。
        PAL.set(theme);
        let hint=hint_color();
        check(hint,p.draft,4.5);
        assert!(palette::contrast(hint,p.draft)<palette::contrast(p.text,p.draft),"{theme:?} 占位提示应比正文淡");
        PAL.set(Theme::Warm);
        if p.light {
            // 浅色主题的阴影是暖棕，不是纯黑。
            assert!(p.shade!=0 && luminance(p.shade)>0.03);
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
                (&f.diff,"+ let n = 1",180.,m.diff_row()-2.),(&f.caption,"Gemini",60.,24.),(&f.single,"工作树",76.,23.),
                // 附件条第二行的「清空全部」、搜索计数、协作卡坐席行与页脚上下文标签。
                (&f.caption,"清空全部",76.,28.),(&f.caption,"Clear all",76.,28.),(&f.caption,"预览图片",78.,28.),
                (&f.single_body,"Claude #21",160.,((m.body*1.55).ceil()+5.).max(29.)),
                (&f.single,"上下文 100%",mono_width("上下文 100%",m.small).ceil()+6.,24.),(&f.single,"Ctx 100%",mono_width("Ctx 100%",m.small).ceil()+6.,24.)] {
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

// 三套主题 × 两档字号 × 阅读双字体 / 纯等宽下，正文文字对正文各类底色 ≥ 7:1，次要文字 ≥ 4.5:1；
// 正文与标题实际用比例字体，代码仍用内嵌等宽，标题字号逐级拉开，行距约 1.65 倍。
#[test]
fn reading_fonts_keep_contrast_scale_and_line_height_in_every_theme_and_size() {
    for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
        let p=theme.palette();
        for bg in [p.bg,p.panel,p.surface,p.bubble[0]] { assert!(palette::contrast(p.text,bg)>=7.,"{theme:?} 正文 {:06X}/{bg:06X}",p.text); }
        for bg in [p.bg,p.panel,p.surface] { assert!(palette::contrast(p.muted,bg)>=4.5,"{theme:?} 次要 {:06X}/{bg:06X}",p.muted); }
    }
    for large in [false,true] {
        for prose in [true,false] {
            PROSE.set(prose);
            let m=Metrics::for_size(large);
            let f=Fonts::from_metrics(m).unwrap();
            PROSE.set(true);
            assert_eq!(f.prose_on,prose);
            unsafe {
                let size=|fmt:&IDWriteTextFormat|fmt.GetFontSize();
                assert_eq!(size(&f.prose),m.body);
                assert!(size(&f.h1)>size(&f.h2) && size(&f.h2)>=size(&f.h3) && size(&f.h3)>=size(&f.prose));
                let mut name=[0u16;64];
                f.prose.GetFontFamilyName(&mut name).unwrap();
                let face=String::from_utf16_lossy(&name[..name.iter().position(|&c|c==0).unwrap()]);
                assert_eq!(face.starts_with("Segoe UI"),prose,"{face}");
                let (mut method,mut line,mut base)=(DWRITE_LINE_SPACING_METHOD_DEFAULT,0.,0.);
                f.prose.GetLineSpacing(&mut method,&mut line,&mut base).unwrap();
                let ratio=if prose { PROSE_LINE } else { 1.55 };
                assert_eq!(line,(m.body*ratio).ceil());
                // 双字体下中文落到雅黑 UI，英文为 Segoe UI。
                if prose {
                    let layout=f.dw.CreateTextLayout(&"中文 Text".encode_utf16().collect::<Vec<_>>(),&f.prose,400.,100.).unwrap();
                    let mut metrics=DWRITE_TEXT_METRICS::default();
                    layout.GetMetrics(&mut metrics).unwrap();
                    assert_eq!(metrics.lineCount,1);
                    assert!(metrics.height>=line-1.);
                }
            }
        }
    }
}
