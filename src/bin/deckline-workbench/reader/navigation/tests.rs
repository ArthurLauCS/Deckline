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
            for cell in &line.cells {
                let link=&cell.links[0];
                let range=link.range();
                let mut hit=DWRITE_HIT_TEST_METRICS::default();
                let (mut x,mut y)=(0.,0.);
                let end=range.startPosition+link.label.encode_utf16().count() as u32-1;
                unsafe { cell.layout.HitTestTextPosition(end,false,&mut x,&mut y,&mut hit).unwrap(); }
                let x=28.+line.gutter+cell.left+hit.left+0.75*hit.width;
                let y=HEADER+top+line.pad+hit.top+hit.height/2.;
                assert_eq!(r.link_at(x,y),Some(link));
                assert!(r.link_at(14.,y).is_none());
            }
        }
        assert!(r.link_at(36.,HEADER-1.).is_none());
    });
}

// 用真实 DirectWrite 和 Direct2D 画到内存位图，点击上一帧实际显示的位置。
fn viewport(test:impl FnOnce(&Paint)) { viewport_at(Fonts::new().unwrap(),test) }

fn viewport_at(fonts:Fonts,test:impl FnOnce(&Paint)) {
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
        test(&Paint { gfx:&gfx,fonts:&fonts,press:None });
        gfx.dc.EndDraw(None,None).unwrap();
        drop(target);
        drop(gfx);
        CoUninitialize();
    }
}

#[test]
fn empty_viewport_accepts_home_and_scrollbar_before_the_first_line() {
    viewport(|paint|{
        let mut r=Reader::new(History::default());
        r.draw_rows(paint,420.,300.).unwrap();
        r.jump(0);
        r.begin_seek(125.);
        r.seek(208.);
        r.draw_rows(paint,420.,300.).unwrap();
        assert!(r.visible.is_empty());
        r.begin("第一条问题","Codex");
        r.draw_rows(paint,420.,300.).unwrap();
        assert_eq!(r.first,0);
    });
}

#[test]
fn small_wheel_move_during_output_leaves_the_bottom() {
    viewport(|paint| {
        let mut r=Reader::new(History::demo(10));
        r.set_work(26.);
        r.tail();
        r.draw(paint,540.,530.).unwrap();
        assert!(r.following());
        r.scroll(-10.);
        r.draw(paint,540.,530.).unwrap();
        assert!(!r.following(),"工作提示还有一部分在屏幕外，不能因为末行正文可见就跟随");
        let (top,thumb,_)=r.bar();
        assert!(top+thumb<r.header+r.height-0.1);
    });
}

#[test]
fn manual_scroll_wins_over_pending_layout_and_stream_follow() {
    viewport(|paint| {
        let mut r=Reader::new(History::demo(10));
        let draw=|r:&mut Reader,h|r.draw(paint,540.,h).unwrap();
        r.tail();
        draw(&mut r,530.);
        let bottom=r.first;
        r.scroll(-460.);
        draw(&mut r,505.);
        assert!(r.first<bottom && !r.following(),"输入区变化后不能按旧帧重新跟随");
        r.tail();
        draw(&mut r,505.);
        r.begin_seek(260.);
        let at=r.first;
        r.append("\n下一段",true);
        draw(&mut r,505.);
        assert_eq!(r.first,at,"滑块移动和下一帧之间的正文不能抢走阅读位置");
    });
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
    // 英文界面写的图片行一样挂得上缩略图，再长的提问也只折叠文字。
    let mut english=Reader::new(History::default());
    english.begin_with_images("What is in this picture?\n〔Image · 880×640 · sample.png〕","Codex",vec![url.clone()]);
    english.finish(false);
    let mut long=Reader::new(History::default());
    long.begin_with_images(&format!("{}〔Image · 880×640 · sample.png〕","one line\n".repeat(8)),"Codex",vec![url.clone()]);
    long.finish(false);
    for r in [&mut english,&mut long] {
        let (&row,_)=r.history.images.iter().next().expect("图片挂在图片那一行");
        assert!(r.history.images.len()==1 && r.history.text(row).starts_with("〔Image · "));
    }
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

#[test]
fn narrow_bottom_bar_never_overlaps_or_goes_negative_in_both_sizes() {
    for large in [false,true] {
        viewport_at(Fonts::from_metrics(crate::style::Metrics::for_size(large)).unwrap(),|p|{
            for preference in [None,Some(160)] {
                let mut r=Reader::new(History::demo(12));
                r.nav_preference=preference;
                for w in (300..=520).step_by(4).map(|w|w as f32) {
                    r.draw(p,w,560.).unwrap();
                    r.scroll(-400.);
                    r.draw(p,w,560.).unwrap();
                    r.append("后续",false);
                    r.draw(p,w,560.).unwrap();
                    let bar=r.bar_layout();
                    assert!(bar.fresh.is_some() && bar.inputs.is_some(),"{w}");
                    let mut rects=[bar.toggle,bar.fresh,bar.inputs].into_iter().flatten().collect::<Vec<_>>();
                    rects.sort_by(|a,b|a[0].total_cmp(&b[0]));
                    for r in &rects { assert!(r[2]>=30. && r[0]>=12. && r[0]+r[2]<=w-54.+0.01,"{w} {large} {r:?}"); }
                    for pair in rects.windows(2) { assert!(pair[0][0]+pair[0][2]<=pair[1][0]+0.01,"{w} {large} {pair:?}"); }
                    // 放得下时完整显示「有新内容」。
                    if w>=480. && preference.is_none() { assert!(!bar.short[1],"{w} {large}"); }
                    r.tail();
                }
            }
        });
    }
}

#[test]
fn headings_grow_by_level_and_diff_blocks_keep_padding_and_a_gap() {
    // 两档字号 × 阅读双字体 / 纯等宽：标题逐级变大，三级及以下至少半粗；双字体下三级标题也大于正文，正文用比例字体。
    for (large,prose) in [(false,true),(true,true),(false,false),(true,false)] {
        crate::style::PROSE.set(prose);
        let fonts=Fonts::from_metrics(crate::style::Metrics::for_size(large)).unwrap();
        crate::style::PROSE.set(true);
        assert_eq!(fonts.prose_on,prose);
        let size=|kind|{
            let line=Line::new(kind,"标题 Title",&fonts,400.,None).unwrap();
            let layout=&line.cells[0].layout;
            let mut weight=DWRITE_FONT_WEIGHT_NORMAL;
            unsafe { layout.GetFontWeight(0,&mut weight,None).unwrap(); let mut size=0.; layout.GetFontSize(0,&mut size,None).unwrap(); (size,weight) }
        };
        let body=size(Kind::Text).0;
        for level in 3..=6 {
            let (s,w)=size(Kind::Markdown(level));
            assert!(s>=body && w.0>=DWRITE_FONT_WEIGHT_SEMI_BOLD.0,"{level}");
            if prose { assert!(s>body); } else { assert_eq!(w,DWRITE_FONT_WEIGHT_BOLD); }
        }
        let family=|kind|{
            let line=Line::new(kind,"正文 Body",&fonts,400.,None).unwrap();
            let mut name=[0u16;64];
            unsafe { line.cells[0].layout.GetFontFamilyName(0,&mut name,None).unwrap(); }
            String::from_utf16_lossy(&name[..name.iter().position(|&c|c==0).unwrap()])
        };
        for kind in [Kind::Text,Kind::Table,Kind::User,Kind::Markdown(1)] {
            let face=family(kind);
            assert_eq!(face.starts_with("Segoe UI"),prose,"{kind:?} {face}");
        }
        assert_eq!(family(Kind::Code),"Maple Mono NF CN");
        assert!(size(Kind::Markdown(2)).0>size(Kind::Markdown(3)).0 && size(Kind::Markdown(1)).0>size(Kind::Markdown(2)).0);
    }
    viewport(|p|{
        let mut h=History::default();
        h.begin("问题","Codex");
        h.append("说明\n```diff\n-old\n+new\n```\n```rust\nlet n = 1;\n```\n结束");
        h.finish(false);
        let mut r=Reader::new(h);
        r.draw(p,640.,700.).unwrap();
        let rows=(0..r.order.len()).map(|i|(r.row(i).kind,r.cache[&i].band,r.cache[&i].outer)).collect::<Vec<_>>();
        let remove=rows.iter().position(|v|v.0==Kind::Remove).unwrap();
        assert_eq!(rows[remove].1.0,BLOCK_PAD);
        assert_eq!((rows[remove+1].0,rows[remove+1].1.1,rows[remove+1].2),(Kind::Add,BLOCK_PAD,BLOCK_GAP));
        assert_eq!(rows[remove+2].0,Kind::Label);
        let code=rows.iter().position(|v|v.0==Kind::Code).unwrap();
        assert_eq!((rows[code].1,rows[code].2),((BLOCK_PAD,BLOCK_PAD),BLOCK_GAP));
    });
}

#[test]
fn answer_copy_and_subagent_buttons_report_hover_targets_and_turn_time() {
    viewport(|p|{
        let mut r=Reader::new(History::default());
        r.begin("问题","Claude");
        r.append("回答",true);
        r.finish(false);
        r.draw(p,640.,500.).unwrap();
        let answer=(0..r.order.len()).find(|&i|r.row(i).kind==Kind::Answer).unwrap();
        let top=r.visible.iter().find(|v|v.0==answer).unwrap().1+HEADER;
        let right=16.+r.width;
        assert_eq!(r.control_at(right-40.,top+10.),Some([right-74.,top+3.,68.,23.]));
        assert!(r.durations.contains_key(&r.order[answer].0));
        assert_eq!(answer_tone("Claude"),Agent::Claude.tone());
        assert_eq!(answer_tone("Codex / 回复"),Agent::Codex.tone());
    });
}

// 单栏宽窗正文最宽 820 居中，代码块与表格最宽 960 同中心；双栏或窄窗铺满。
// 链接、选区、折叠批次行和协作四操作都按绘制时的同一套坐标命中。
#[test]
fn a_wider_cell_below_the_viewport_repaints_a_visible_table_only() {
    viewport(|p|{
        let mut r=Reader::new(History::default());
        r.append(&format!("|A|B|\n|---|---|\n{}","|a|b|\n".repeat(40)),false);
        r.draw(p,740.,330.).unwrap();
        assert!(r.fresh && !r.following());
        let first=r.first;
        let initial=r.cache[&0].cells[1].left;
        assert!(r.append("|从视口外补进来的长单元格|b|\n",false),"可见的表头要重新绘制");
        r.draw(p,740.,330.).unwrap();
        assert_eq!(r.first,first);
        assert!(r.cache[&0].cells[1].left>initial);
        assert!(!r.append("\n|头|列|\n|-|-|\n|屏幕外的另一张表|2|\n",false));
        assert!(!r.visible.is_empty() && r.cache.contains_key(&0));
    });
}

#[test]
fn late_wide_cells_realign_the_visible_header_and_all_rows() {
    viewport(|p|{
        let mut r=Reader::new(History::default());
        r.append("|A|B|\n|---|---|\n|a|b|\n",true);
        r.draw(p,740.,540.).unwrap();
        let initial=r.cache[&0].cells[1].left;
        r.append("|第一列有较长的中文说明，后来的内容也要和表头对齐|b|\n",true);
        r.draw(p,740.,540.).unwrap();
        let x=r.cache[&0].cells[1].left;
        assert!(x>initial+25.,"表头没有跟随数据行更新列宽");
        for i in [1,2] { assert_eq!(x,r.cache[&i].cells[1].left); }
        r.append(&"|a|b|\n".repeat(150),true);
        r.draw(p,740.,540.).unwrap();
        assert_eq!(x,r.cache[&152].cells[1].left);
        r.jump(0);
        r.draw(p,740.,540.).unwrap();
        assert_eq!(x,r.cache[&0].cells[1].left);
    });
}

#[test]
fn streamed_table_replaces_already_drawn_header() {
    viewport(|p|{
        let mut r=Reader::new(History::default());
        r.append("| **名称** | `a|b` |\r\n",true);
        r.draw(p,740.,540.).unwrap();
        let head=r.order.len()-2;
        assert_eq!(r.cache[&head].cells.len(),1);
        for chunk in ["|:---","|---:|\r","\n| 修复 | 路径 |\n"] { r.append(chunk,true); }
        r.draw(p,740.,540.).unwrap();
        assert_eq!(r.row(head).kind,Kind::Table);
        assert_eq!(r.cache[&head].cells.len(),2);
        assert_eq!(r.cache[&(head+1)].cells.len(),2);
    });
}

#[test]
fn wide_single_column_centers_text_and_every_hit_follows_the_drawn_column() {
    use crate::history::operation::{Operation,State};
    viewport(|p|{
        let build=||{
            let mut h=History::default();
            h.line(Kind::Text,"打开 [main.rs](file:///C:/Work/main.rs) 查看正文链接与选区。");
            h.line(Kind::Code,"let wide_code_line = 1;");
            let mut r=Reader::new(h);
            for n in 0..3 { r.operation(Operation::local(&n.to_string(),"Bash",format!("第{n}次检查"),State::Passed,"pwd","输出"),true); }
            r.relay_action_row(7,true);
            r
        };
        for (single,w,expect) in [(true,1400.,Some((READ_MAX,WIDE_MAX))),(false,1400.,None),(true,900.,Some((READ_MAX,856.))),(true,680.,None)] {
            let mut r=build();
            r.single=single;
            r.draw(p,w,900.).unwrap();
            let (left,width)=r.column();
            let avail=w-44.;
            match expect {
                Some((text,wide))=>{
                    assert_eq!(width,text);
                    assert!((left-(16.+((avail-text)/2.).floor())).abs()<0.01);
                    let code=(0..r.order.len()).find(|&i|r.row(i).kind==Kind::Code).unwrap();
                    let (sx,sw)=r.span(code);
                    assert_eq!(sw,wide);
                    assert!(((sx+sw/2.)-(left+width/2.)).abs()<=1.,"代码块与正文同中心");
                }
                None=>assert_eq!((left,width),(16.,avail)),
            }
            // 链接：按实际字形位置点中，正文左缘外不命中。
            let text=(0..r.order.len()).find(|&i|r.row(i).kind==Kind::Text).unwrap();
            let top=r.visible.iter().find(|v|v.0==text).unwrap().1;
            let line=&r.cache[&text];
            let link=line.cells[0].links[0].clone();
            let mut hit=DWRITE_HIT_TEST_METRICS::default();
            let (mut x,mut y)=(0.,0.);
            unsafe { line.cells[0].layout.HitTestTextPosition(link.range().startPosition+1,false,&mut x,&mut y,&mut hit).unwrap(); }
            let (lx,ly)=(left+12.+line.gutter+hit.left+hit.width/2.,HEADER+top+line.pad+hit.top+hit.height/2.);
            assert_eq!(r.link_at(lx,ly).map(|l|l.label.clone()),Some(link.label.clone()),"{single} {w}");
            assert!(r.link_at(left-14.,ly).is_none());
            // 回执行：命中范围就是绘制的正文列，左缘外 20 DIP 不命中、右缘内命中。
            r.receipts.insert(r.order[text].0,(0,0));
            let ry=HEADER+top+4.;
            assert_eq!(r.receipt_at(left+1.,ry),Some((0,0)),"{single} {w}");
            assert_eq!(r.receipt_at(left+width-2.,ry),Some((0,0)),"{single} {w} 右侧状态处");
            assert!(r.receipt_at(left-10.,ry).is_none() && r.receipt_at(left-19.,ry).is_none(),"{single} {w} 左缘外");
            assert!(r.receipt_at(left+width+1.,ry).is_none());
            r.receipts.clear();
            // 选区：点中第 1 个字后，选区起点就是这个字。
            unsafe { line.cells[0].layout.HitTestTextPosition(1,false,&mut x,&mut y,&mut hit).unwrap(); }
            assert!(r.down(left+12.+hit.left+1.,ly));
            assert_eq!(r.select.map(|s|s.0),Some((text,1)));
            // 协作结束后只剩原文和进度能点，进行中四个都能点。
            let points=r.relay_action_points();
            assert_eq!(points.iter().filter(|v|r.relay_action_at(v.2,v.3).is_some()).count(),2);
            for &row in r.relay_actions.keys() { r.action_states.insert(row,(true,false)); }
            // 协作四操作：中心点都命中对应操作，且都落在正文列内。
            let points=r.relay_action_points();
            assert_eq!(points.len(),4);
            for (entry,n,x,y) in points {
                assert!((left..left+width).contains(&x));
                assert_eq!(r.relay_action_at(x,y),Some((entry,n)));
            }
            assert!(r.relay_action_at(left-30.,r.relay_action_points()[0].3).is_none());
            // 折叠批次行：在列内点开，列外不动。
            let batch=(0..r.order.len()).find(|&i|r.order[i].1==BATCH).unwrap();
            let by=HEADER+r.visible.iter().find(|v|v.0==batch).unwrap().1+18.;
            let row=r.order[batch].0;
            r.down(left-10.,by);
            assert!(!r.batches[&row].open);
            r.down(left+40.,by);
            assert!(r.batches[&row].open,"{single} {w}");
        }
    });
}

// 长路径只显示末两级，复制与搜索仍取完整原文，悬停和打开拿完整路径。
#[test]
fn short_paths_copy_and_search_the_full_source() {
    viewport(|p|{
        let source="改动在 src/bin/deckline-workbench/window/tabs.rs:128 和 `C:/Work/Deckline/reader/links.rs` 里。";
        let mut h=History::default();
        h.line(Kind::Text,source);
        let mut r=Reader::new(h);
        r.draw(p,640.,400.).unwrap();
        let line=&r.cache[&0];
        let mut m=DWRITE_TEXT_METRICS::default();
        unsafe { line.cells[0].layout.GetMetrics(&mut m).unwrap(); }
        let mut full=DWRITE_TEXT_METRICS::default();
        let plain=crate::style::Fonts::new().unwrap();
        unsafe { plain.dw.CreateTextLayout(&source.encode_utf16().collect::<Vec<_>>(),&plain.prose,10000.,100.).unwrap().GetMetrics(&mut full).unwrap(); }
        assert!(m.widthIncludingTrailingWhitespace<full.widthIncludingTrailingWhitespace-60.,"显示应比原文短");
        assert_eq!(line.cells[0].links.len(),2);
        assert!(line.cells[0].links.iter().all(|l|source.contains(&l.label)));
        r.select=Some(((0,0),(0,source.encode_utf16().count() as u32)));
        assert_eq!(r.selected(),source);
        r.start_search("deckline-workbench".into());
        while r.searching() { r.search_slice(); }
        assert_eq!(r.search_count(),Some((1,1)));
        assert_eq!(r.selected(),"deckline-workbench");
    });
}
