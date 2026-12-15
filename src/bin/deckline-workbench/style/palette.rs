// 一处装配颜色，原生控件在提交给 GDI 时才交换红蓝通道。
pub struct Palette {
    pub light:bool,
    pub bg:u32,
    pub panel:u32,
    pub surface:u32,
    pub code:u32,
    pub line:u32,
    pub hover:u32,
    pub popup:u32,
    pub menu_hover:u32,
    pub edge:u32,
    pub text:u32,
    pub muted:u32,
    pub accent:u32,
    pub link:u32,
    pub pos:u32,
    pub neg:u32,
    pub plus:u32,
    pub minus:u32,
    pub select:u32,
    pub track:u32,
    pub output:u32,
    pub danger:u32,
    pub gold:u32,
    pub accent_soft:u32,
    pub accent_line:u32,
    pub inline:[u32;3],
    pub path:[u32;3],
    pub bubble:[u32;2],
    pub draft:u32,
    pub agents:[u32;3],
}

pub fn warm()->Palette {
    let (bg,accent)=(0x1c1b19,0xff9b67);
    Palette {
        light:false,
        bg,
        panel:0x161513,
        surface:0x262522,
        code:0x141311,
        line:0x383632,
        hover:0x393630,
        popup:0x282623,menu_hover:0x4c463d,
        edge:0x4a4741,
        text:0xeeeae3,
        muted:0xb2afa6,
        accent,
        link:0x96caff,
        pos:0x97e1b1,
        neg:0xff9995,
        plus:0x19362a,
        minus:0x412627,
        select:0x325578,
        track:0x716e67,
        output:0x211f1c,
        danger:0xb82d37,
        gold:0xffc564,
        accent_soft:blend(bg,accent,0.10),accent_line:blend(bg,accent,0.58),
        inline:[0x35312c,0x524c43,0xffd099],
        path:[0x1e3244,0x335573,0x90ccff],
        bubble:[0x2f2b26,0x4d453c],
        draft:0x292724,
        agents:[0xf3f7ff,0xd97757,0xa78bfa],
    }
}

#[derive(Clone,Copy,Default,PartialEq,Eq,Debug)]
pub enum Theme { #[default] Warm, Ink, Paper }

impl Theme {
    pub fn parse(key:&str)->Self { match key { "ink"=>Self::Ink,"paper"=>Self::Paper,_=>Self::Warm } }
    pub fn key(self)->&'static str { match self { Self::Warm=>"warm",Self::Ink=>"ink",Self::Paper=>"paper" } }
    pub fn palette(self)->&'static Palette {
        use std::sync::LazyLock;
        static WARM:LazyLock<Palette>=LazyLock::new(warm);
        static INK:LazyLock<Palette>=LazyLock::new(||{
            let (bg,accent)=(0x101b26,0x62d8e7);
            Palette {
                bg,panel:0x0b141e,surface:0x182735,code:0x0b1520,line:0x294050,hover:0x223947,popup:0x192938,menu_hover:0x305063,edge:0x486174,
                text:0xe4eff7,muted:0xadc1d0,accent,link:0x93ccff,pos:0x92e0bb,neg:0xffaaa4,plus:0x13392f,minus:0x402634,
                select:0x295675,track:0x627f95,output:0x13212e,accent_soft:blend(bg,accent,0.11),accent_line:blend(bg,accent,0.62),
                inline:[0x213745,0x365365,0xa8f2f1],path:[0x192f49,0x36587d,0x99d2ff],bubble:[0x1a3042,0x355167],draft:0x152736,
                ..warm()
            }
        });
        static PAPER:LazyLock<Palette>=LazyLock::new(||{
            let (bg,accent)=(0xfaf6ed,0x963c12);
            Palette {
                light:true,bg,panel:0xf2ede2,surface:0xfffcf6,code:0xf4efe5,line:0xded8cb,hover:0xe8e1d5,popup:0xfffcf7,menu_hover:0xd8cebb,edge:0x918879,
                text:0x2b2926,muted:0x58544d,accent,link:0x14558a,pos:0x145b36,neg:0x922633,plus:0xd9f1dc,minus:0xfbdeda,
                select:0xbad6ea,track:0x82796d,output:0xf0ebdf,danger:0xb82d37,gold:0x805207,
                accent_soft:blend(bg,accent,0.09),accent_line:blend(bg,accent,0.74),
                inline:[0xf1e4cd,0xd9c5a4,0x753906],path:[0xdfeef5,0xacc8d8,0x114d78],bubble:[0xf3e7d5,0xdcc7ae],draft:0xfffdf8,
                agents:[0x315570,0x983f27,0x6441a3],
            }
        });
        match self { Self::Warm=>&WARM,Self::Ink=>&INK,Self::Paper=>&PAPER }
    }
}

// 每个绘图线程只切换不可变调色板的引用。独立守卫从同一份设置读取。
thread_local! { static CURRENT:std::cell::Cell<Theme>=const { std::cell::Cell::new(Theme::Warm) }; }
pub struct ActivePalette;
pub static PAL:ActivePalette=ActivePalette;
pub const THEME_CHANGED:u32=0x8000+121;
impl ActivePalette {
    pub fn theme(&self)->Theme { CURRENT.get() }
    pub fn set(&self,theme:Theme) { CURRENT.set(theme); }
}
impl std::ops::Deref for ActivePalette {
    type Target=Palette;
    fn deref(&self)->&Palette { self.theme().palette() }
}

pub fn settings_path()->Option<std::path::PathBuf> {
    if cfg!(test) { return None }
    let root=std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    root.is_absolute().then(||root.join("Deckline/Workbench/projects.txt"))
}

pub fn blend(from:u32,to:u32,t:f32)->u32 {
    let channel=|shift:u32| {
        let a=((from>>shift)&255) as f32;
        let b=((to>>shift)&255) as f32;
        (a+(b-a)*t.clamp(0.,1.)).round() as u32
    };
    (channel(16)<<16)|(channel(8)<<8)|channel(0)
}

pub fn bgr(rgb:u32)->u32 { rgb.swap_bytes()>>8 }
