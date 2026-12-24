//! 字体只注册到工作台进程。DirectWrite 使用独立的字体集合，不查询系统是否安装。
use windows::{core::{Interface,PCWSTR,Result,w},Win32::Graphics::{DirectWrite::*,Gdi::AddFontMemResourceEx}};

pub const FAMILY:PCWSTR=w!("Maple Mono NF CN");
const FILES:[&[u8];2]=[include_bytes!("fonts/MapleMono-NF-CN-Regular.ttf"),include_bytes!("fonts/MapleMono-NF-CN-Bold.ttf")];

pub fn register() {
    // 单文件分发也要带上授权全文，避免 release 链接时剔除未引用数据。
    std::hint::black_box(include_bytes!("fonts/OFL-MapleMono.txt"));
    static INIT:std::sync::Once=std::sync::Once::new();
    INIT.call_once(||for file in FILES {
        let mut count=0;
        // GDI 的私有内存字体随进程释放。
        let handle=unsafe { AddFontMemResourceEx(file.as_ptr().cast(),file.len() as u32,None,&mut count) };
        debug_assert!(!handle.is_invalid() && count>0);
    });
}

struct Private {
    factory:IDWriteFactory5,
    loader:IDWriteInMemoryFontFileLoader,
    fonts:IDWriteFontCollection,
}

impl Drop for Private {
    fn drop(&mut self) { unsafe { let _=self.factory.UnregisterFontFileLoader(&self.loader); } }
}

fn load(dw:&IDWriteFactory)->Result<Private> {
    unsafe {
        let factory:IDWriteFactory5=dw.cast()?;
        let loader=factory.CreateInMemoryFontFileLoader()?;
        factory.RegisterFontFileLoader(&loader)?;
        let build=||->Result<IDWriteFontCollection> {
            let builder=factory.CreateFontSetBuilder()?;
            for data in FILES {
                // 静态内嵌数据在工厂的整个生命周期有效，无需为每个面板复制字库。
                let file=loader.CreateInMemoryFontFileReference(dw,data.as_ptr().cast(),data.len() as u32,&loader)?;
                builder.AddFontFile(&file)?;
            }
            factory.CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?.cast()
        };
        let fonts=build().inspect_err(|_|{ let _=factory.UnregisterFontFileLoader(&loader); })?;
        Ok(Private {factory,loader,fonts})
    }
}

pub fn collection(dw:&IDWriteFactory)->Option<IDWriteFontCollection> {
    thread_local! { static SET:std::cell::OnceCell<Option<Private>>=const { std::cell::OnceCell::new() }; }
    SET.with(|cell|cell.get_or_init(||load(dw).ok()).as_ref().map(|v|v.fonts.clone()))
}

#[test]
fn bundled_regular_and_bold_are_present_in_a_private_collection() {
    register();
    unsafe {
        let dw:IDWriteFactory=DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
        let fonts=collection(&dw).unwrap();
        let (mut i,mut present)=(0,Default::default());
        fonts.FindFamilyName(FAMILY,&mut i,&mut present).unwrap();
        assert!(present.as_bool());
        let family=fonts.GetFontFamily(i).unwrap();
        // DirectWrite 还可能列出合成的斜体，核对实际使用的两个字重。
        for weight in [DWRITE_FONT_WEIGHT_NORMAL,DWRITE_FONT_WEIGHT_BOLD] {
            let face=family.GetFirstMatchingFont(weight,DWRITE_FONT_STRETCH_NORMAL,DWRITE_FONT_STYLE_NORMAL).unwrap();
            assert_eq!(face.GetWeight(),weight);
            assert_eq!(face.GetSimulations(),DWRITE_FONT_SIMULATIONS_NONE);
        }
    }
}
