use super::*;
use crate::gfx::Gfx;
use windows::Win32::{Graphics::{Direct2D::Common::*,Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM},System::Com::*};

#[test]
fn actual_glyphs_determine_web_and_file_hits_including_wrapped_table_cells() {
    viewport(|p|{
        let mut history=History::default();
        history.line(Kind::Table,"😀 [说明](https://example.org/api)|src/很长的文件名字用于换行检查/another/path/file.rs:15");
        history.line(Kind::Code,"C:/project/test.txt");
        let mut r=Reader::new(history);
        r.draw(p,440.,540.).unwrap();
        for &(i,top) in &r.visible {
            let line=&r.cache[&i];
            for (n,cell) in line.cells.iter().enumerate() {
                let link=&cell.links[0];
                let range=link.range();
                let mut hit=DWRITE_HIT_TEST_METRICS::default();
                let (mut x,mut y)=(0.,0.);
                let end=range.startPosition+link.label.encode_utf16().count() as u32-1;
                unsafe { cell.layout.HitTestTextPosition(end,false,&mut x,&mut y,&mut hit).unwrap(); }
                let x=32.+line.gutter+n as f32*r.width/line.cells.len() as f32+hit.left+0.75*hit.width;
                let y=HEADER+top+line.pad+hit.top+hit.height/2.;
                assert_eq!(r.link_at(x,y),Some(link));
                assert!(r.link_at(14.,y).is_none());
            }
        }
        assert!(r.link_at(36.,HEADER-1.).is_none());
    });
}

// 用真实 DirectWrite 和 Direct2D 画到内存位图，点击上一帧实际显示的位置。
fn viewport(test:impl FnOnce(&Paint)) {
    unsafe {
        CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok().unwrap();
        let factory:ID2D1Factory1=D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED,None).unwrap();
        let gfx=Gfx::new(&factory).unwrap();
        let props=D2D1_BITMAP_PROPERTIES1 {
            pixelFormat:D2D1_PIXEL_FORMAT { format:DXGI_FORMAT_B8G8R8A8_UNORM,alphaMode:D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX:96.,dpiY:96.,bitmapOptions:D2D1_BITMAP_OPTIONS_TARGET,..Default::default()
        };
        let target=gfx.dc.CreateBitmap(D2D_SIZE_U { width:1080,height:960 },None,0,&props).unwrap();
        gfx.dc.SetTarget(&target);
        gfx.dc.BeginDraw();
        test(&Paint { gfx:&gfx,fonts:&Fonts::new().unwrap(),press:None });
        gfx.dc.EndDraw(None,None).unwrap();
        drop(target);
        drop(gfx);
        CoUninitialize();
    }
}

#[test]
fn inputs_jump_in_wide_and_narrow_windows_with_live_output() {
    viewport(|paint| {
        let mut r=Reader::new(History::demo(120));
        let tool=(0..r.order.len()).find(|&i|r.row(i).kind==Kind::Tool).unwrap();
        r.expand(tool,Vec::new());
        r.begin("第 121 问\n第二段😀","Codex");
        r.append("本轮回复",true);
        r.finish(false);
        r.turn_info("完成于 15:30 · 用时 2 秒",true);
        for w in [540.,1024.] {
            let draw=|r:&mut Reader|r.draw(paint,w,530.).unwrap();
            draw(&mut r);
            let bottom=530.-FOOT;
            assert_eq!(HEADER+r.height,bottom-BAR);
            assert!(r.click_overlay(w-100.,bottom-20.));
            draw(&mut r);
            let inputs=r.navigation.inputs.as_mut().unwrap();
            assert_eq!(inputs.history.questions.len(),121);
            assert!(inputs.history.rows.iter().all(|row|row.kind==Kind::User));
            assert_eq!(inputs.history.text(inputs.order.len()-1),"第二段😀");
            assert!(!r.following());
            r.scroll(-720.);
            draw(&mut r);
            let inputs=r.navigation.inputs.as_ref().unwrap();
            let (i,dy)=inputs.visible[1];
            let target=inputs.history.questions.partition_point(|q|q.0<=i)-1;
            assert!(target>0 && target<120);
            assert!(r.click_overlay(40.,HEADER+dy+10.));
            draw(&mut r);
            assert!(r.navigation.inputs.is_none());
            assert_eq!(r.reading_question(),Some(target));
            assert_eq!(r.order[r.first].0,r.history.questions[target].0);
            r.append("后续更新",false);
            draw(&mut r);
            assert!(r.fresh);
            assert_eq!(r.reading_question(),Some(target));
            let [x,y,width,height]=r.new_content().unwrap();
            assert_eq!(2.*x+width,w+r.nav);
            assert!(r.click_overlay(x+width/2.,y+height/2.));
            draw(&mut r);
            assert!(!r.fresh && r.following());
            assert!(r.click_overlay(w-100.,bottom-20.));
            draw(&mut r);
            let inputs=r.navigation.inputs.as_ref().unwrap();
            let y=inputs.visible.last().unwrap().1;
            assert!(r.click_overlay(50.,HEADER+y+5.));
            draw(&mut r);
            assert_eq!(r.reading_question(),Some(120));
            assert!(r.click_overlay(w-30.,bottom-20.));
            draw(&mut r);
            assert!(r.following());
        }
    });
}

#[test]
fn posted_generated_and_archived_pictures_draw_and_zoom_without_following_links() {
    let url=std::thread::spawn(||{
        let mut dib=vec![0;40];
        dib[..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&880u32.to_le_bytes());
        dib[8..12].copy_from_slice(&640u32.to_le_bytes());
        dib[12]=1;
        dib[14]=24;
        dib.resize(40+880*640*3,100);
        picture::load(&picture::bmp(dib).unwrap()).unwrap().url
    }).join().unwrap();
    let mut live=Reader::new(History::default());
    live.begin_with_images("看看这张图\n〔图片 · 880×640 · 示例.png〕","Codex",vec![url.clone()]);
    live.generated_image(url.split_once(',').unwrap().1,true);
    live.append("已经画好了",true);
    live.finish(false);
    let archive=format!(r#"{{"role":"user","content":[{{"type":"input_image","image_url":"{url}"}}]}}
{{"role":"assistant","content":[{{"type":"output_image","url":"{url}"}}]}}
{{"role":"assistant","content":[{{"type":"image","url":"https://example.invalid/ignore.png"}},{{"type":"image","url":"file:///C:/ignore.png"}}]}}"#);
    let saved=Reader::new(crate::history::parse(archive.as_bytes(),None).unwrap());
    viewport(|paint| {
        for mut r in [live,saved] {
            assert_eq!(r.history.images.len(),2);
            assert!(r.history.rows.iter().all(|row|!row.text.contains("base64")));
            let draw=|r:&mut Reader|r.draw(paint,720.,880.).unwrap();
            draw(&mut r);
            assert_eq!(r.navigation.thumbnails.len(),2);
            let started=std::time::Instant::now();
            while r.navigation.thumbnails.values().any(|(image,_)|matches!(image,Preview::Waiting {..})) {
                assert!(started.elapsed().as_secs()<5);
                std::thread::sleep(std::time::Duration::from_millis(2));
                draw(&mut r);
            }
            for row in r.history.images.keys().copied().collect::<Vec<_>>() {
                let (image,bounds)=&r.navigation.thumbnails[&row];
                let Preview::Ready(bitmap)=image else { panic!("未加载缩略图") };
                assert_eq!(unsafe { bitmap.GetSize() }.width,384.);
                assert!(bounds.right-bounds.left>100.);
                assert!(r.click_overlay(bounds.left+8.,bounds.top+8.));
                draw(&mut r);
                while matches!(r.navigation.zoom,Some(Preview::Waiting {..})) {
                    assert!(started.elapsed().as_secs()<5);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    draw(&mut r);
                }
                let Some(Preview::Ready(zoom))=&r.navigation.zoom else { panic!("未加载大图") };
                assert_eq!(unsafe { zoom.GetSize() }.width,880.);
                assert!(!r.following());
                assert!(r.close_overlay());
                draw(&mut r);
            }
            assert_eq!(r.history.inputs().images.len(),1);
            r.release_images();
            assert!(r.navigation.thumbnails.is_empty());
            assert!(r.navigation.zoom.is_none());
        }
    });
}
