use super::*;
use std::time::Duration;

#[test]
fn sent_paste_preserves_prompts_blank_lines_unicode_and_replay() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    let body="第一行 🙂\r\n\r\n最后一行\r\n".repeat(20);
    app.draft.replace("检查这段");
    app.draft.select(4,4);
    app.paste_text(body.clone()).unwrap();
    let draft=app.draft.text();
    assert!(draft.contains(PREFIX));
    let (prompt,display)=app.files.prepare(&draft).unwrap();
    assert_eq!(display,format!("检查这段{body}"));
    assert_eq!(display,prompt.text);
    let (client,emit,receive)=crate::codex::Client::local_queue();
    app.chat.client=Some(client);
    app.reader=Reader::new(History::default());
    app.submit(hwnd);
    assert_eq!(receive().as_deref().map(crate::dispatch::original),Some(display.as_str()));
    emit.send(crate::codex::Event::Running).unwrap();
    app.poll(hwnd);
    assert!(app.draft.text().is_empty());
    let output=app.reader.history.outputs[&1].clone();
    assert_eq!(output.original(),Some(display.as_str()));
    assert_eq!(copy_rows(&output.load().unwrap()),display);
    app.read_detail(hwnd,1,false,false);
    let start=Instant::now();
    while app.details.is_some() {
        assert!(start.elapsed()<Duration::from_secs(5));
        app.event(hwnd,DETAIL,WPARAM(0),LPARAM(0));
        std::thread::yield_now();
    }
    assert!(app.reader.is_expanded(1));
    assert_eq!(copy_rows(app.reader.history.rows[1].details.as_ref().unwrap()),display);
    let mut session=crate::gemini::Session::direct();
    let (_,send)=session.simulated_turn(&display);
    send(crate::codex::Event::Done);
    while session.next().is_ok() {}
    let restored=crate::gemini::Session::load(&crate::json::Json::parse(&session.snapshot()).unwrap()).unwrap();
    let history=crate::history::History::gemini(&restored,&app.directory);
    assert!(history.outputs.values().any(|o|o.original()==Some(display.as_str())));
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

fn solid() -> Vec<u8> {
    let mut dib=vec![0;40];
    dib[..4].copy_from_slice(&40u32.to_le_bytes());
    dib[4]=128;
    dib[8]=128;
    dib[12]=1;
    dib[14]=24;
    for _ in 0..128*128 { dib.extend_from_slice(&[0,0,255]); }
    picture::bmp(dib).unwrap()
}

#[test]
#[ignore = "单独比较长草稿中退格键的额外处理时间"]
fn delete_cost() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.draw(hwnd).unwrap();
    app.draft.replace(&"草稿草稿长行\r\n".repeat(3000));
    for _ in 0..24 { app.paste_text("字".repeat(1024)).unwrap(); }
    app.draft.insert("普通文字");
    let mut samples=Vec::new();
    for _ in 0..100 {
        let start=Instant::now();
        assert!(!app.delete_marker(true));
        samples.push(start.elapsed().as_micros());
    }
    samples.sort_unstable();
    eprintln!("delete check median={}us p95={}us",samples[50],samples[95]);
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn snapshots_preserve_encodings_and_reject_binary() {
    let raw="中文\r\n😀\n";
    let name="sample.rs";
    let mut files=Attachments::default();
    for bytes in [format!("\u{feff}{raw}").into_bytes(),format!("\u{feff}{raw}").encode_utf16().flat_map(u16::to_be_bytes).collect()] {
        files.add(vec![decode(name.into(),bytes).unwrap()]).unwrap();
        assert!(files.prepare("").unwrap().0.text.ends_with(raw));
    }
    assert!(decode("a.bin".into(),vec![0,1,2]).is_err());
    assert!(decode("note.txt".into(),b"Formats WEBP".to_vec()).is_ok());
    assert!(decode("a.bin".into(),vec![255,254,1]).is_err());
    assert!(picture::bmp(vec![0;41]).is_err());
    assert!(files.prepare(&"界".repeat(MAX_TEXT)).is_err());
    let (_tx,rx)=mpsc::channel();
    files.incoming=Some(rx);
    assert!(files.prepare("still reading").is_err());
}

#[test]
fn a_selected_skill_is_explicit_local_and_reversible() {
    let mut files=Attachments::default();
    files.add(vec![Item::Skill("iris".into(),"只输出文字".into())]).unwrap();
    assert!(files.relay_text_only());
    let draft=files.snapshot().unwrap();
    let files=Attachments::restore(&crate::json::Json::parse(&draft).unwrap()).unwrap();
    let (prompt,summary)=files.prepare("按要求检查").unwrap();
    assert_eq!(summary,"按要求检查\n〔技能 · iris〕");
    assert!(prompt.text.ends_with("只输出文字"));
    let mut removed=files;
    removed.items.clear();
    assert_eq!(removed.prepare("原话").unwrap().0.text,"原话");
}

#[test]
fn inline_blocks_preserve_position_selection_and_session() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.paste_text("a\nb\nc\nd\ne".into()).unwrap();
    assert!(app.files.empty());
    app.draft.replace("😀换尾");
    app.draft.select(2,3);
    let body="一\n二\n三\n四\n五\n六\n";
    app.paste_text(body.into()).unwrap();
    let first=app.draft.text();
    assert_eq!(app.files.prepare(&first).unwrap().0.text,format!("😀{body}尾"));
    assert!(app.files.prepare(&first.repeat(2)).is_err());
    assert!(app.files.prepare("摘要已损坏").is_err());
    let second=format!("{first}{}","字".repeat(1001));
    app.paste_text(second.clone()).unwrap();
    let expected=format!("😀{body}{second}尾");
    assert_eq!(app.files.prepare(&app.draft.text()).unwrap().0.text,expected);
    assert!(app.delete_marker(true));
    assert_eq!(app.draft.text(),first);
    unsafe { SendMessageW(app.draft.hwnd,WM_UNDO,None,None); }
    app.sync_blocks();
    assert_eq!(app.files.prepare(&app.draft.text()).unwrap().0.text,expected);
    assert!(app.delete_marker(true));
    app.switch(true);
    assert!(app.files.empty() && app.draft.text().is_empty());
    app.change_thread("one".into(),"test".into(),History::default(),false);
    app.paste_text("x".repeat(1001)).unwrap();
    app.change_thread("two".into(),"test".into(),History::default(),false);
    assert!(app.files.empty() && app.chat.has_draft("one"));
    app.change_thread("one".into(),"test".into(),History::default(),false);
    assert_eq!(app.files.prepare(&app.draft.text()).unwrap().0.text,"x".repeat(1001));
    app.switch(false);
    assert_eq!(app.files.prepare(&app.draft.text()).unwrap().0.text,format!("😀{body}尾"));
    app.draft.select(2,2);
    assert!(app.delete_marker(false));
    assert_eq!(app.draft.text(),"😀尾");
    assert!(app.files.empty());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn queue_preview_keeps_attachments_and_new_typing_separate() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.chat.busy=true;
    let image=std::thread::spawn(||decode("queued.png".into(),solid())).join().unwrap().unwrap();
    app.files.add(vec![image,Item::File("sample.txt".into(),"file contents".into())]).unwrap();
    app.draft.replace("queued");
    app.toggle_queue();
    assert!(app.chat.queue_summary().unwrap().contains('2'));
    app.draft.replace("still editing");
    app.view_queue();
    let history=&app.files.reader.as_ref().unwrap().history;
    assert_eq!(history.images.len(),1);
    assert!(history.rows.iter().any(|r|r.text=="file contents"));
    app.draw(hwnd).unwrap();
    app.toggle_queue();
    assert_eq!(app.draft.text(),"still editing");
    assert_eq!(app.chat.spare.front().unwrap().1.count(),2);
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn saved_image_and_text_restore_without_reading_external_files() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    let image=std::thread::spawn(||decode("纯色.png".into(),solid())).join().unwrap().unwrap();
    app.files.add(vec![image,Item::File("原文.txt".into(),"保存内容😀".into())]).unwrap();
    let (old,_)=app.files.prepare("问题").unwrap();
    let data=crate::json::Json::parse(&app.files.snapshot().unwrap()).unwrap();
    app.files=Attachments::restore(&data).unwrap();
    let (current,_)=app.files.prepare("问题").unwrap();
    assert_eq!((old.text,old.images),(current.text,current.images));
    if let Item::Image(_,p)=&app.files.items[0] {
        assert!(p.pixels.is_empty());
        unsafe { CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok().unwrap(); }
        assert!(p.bitmap(&app.gfx).is_ok());
        unsafe { CoUninitialize(); }
    } else { panic!() }
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn mixed_selection_keeps_supported_files_and_reports_skips() {
    let root=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&root.0).unwrap();
    let good=root.0.join("ok.txt");
    let bad=root.0.join("bad.bin");
    std::fs::write(&good,"sample").unwrap();
    std::fs::write(&bad,[0u8,1,0]).unwrap();
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.attach(hwnd,vec![bad,good]).unwrap();
    let start=Instant::now();
    while a.files.incoming.is_some() {
        assert!(start.elapsed()<Duration::from_secs(5));
        a.poll_files();
        std::thread::yield_now();
    }
    assert_eq!(a.files.items.len(),1);
    assert!(a.info.contains('1'));
    assert!(a.files.prepare("").unwrap().0.text.contains("sample"));
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn completed_attachment_is_collected_for_the_original_hidden_session() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    let (tx,rx)=mpsc::channel();
    app.files.incoming=Some(rx);
    assert!(app.create_slot());
    tx.send(Ok(vec![Item::File("name".into(),"后台附件".into())])).unwrap();
    app.poll_files();
    assert!(app.files.empty());
    assert!(app.slot(0).files.snapshot().unwrap().contains("后台附件"));
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
#[ignore="真实 Gemini 直连，发送工作台内生成的纯色图片，恢复会话后读取隔离目录中的测试文件"]
fn live_gemini_picture_and_read() {
    assert_eq!(std::env::var("DECKLINE_LIVE_RELAY").as_deref(),Ok("1"));
    let dir=std::env::temp_dir().join(format!("deckline-vision-{}",std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("code.txt"),"IVORY-617").unwrap();
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.directory=dir.clone();
    a.switch(true);
    assert!(a.new_gemini() && a.chat.native_gemini());
    let image=std::thread::spawn(||decode("test.png".into(),solid())).join().unwrap().unwrap();
    a.files.add(vec![image]).unwrap();
    for (i,q) in ["No tools. Name the dominant color in the attached picture using a single English word.",
        "Use the read_file tool to read only code.txt in this directory and reply with the exact code. No other tools, no commands."].into_iter().enumerate() {
        a.draft.replace(q);
        a.submit(hwnd);
        assert!(a.chat.busy);
        a.draw(hwnd).unwrap();
        let timeout=Instant::now()+Duration::from_secs(90);
        while a.chat.busy {
            assert!(Instant::now()<timeout);
            if a.poll(hwnd) { a.draw(hwnd).unwrap(); }
            assert!(a.chat.tasks.pending().is_none(),"意外授权");
            std::thread::sleep(Duration::from_millis(25));
        }
        let reply=a.chat.last_reply.as_deref().unwrap_or("");
        eprintln!("{} {reply}",a.chat.status);
        assert!(a.chat.complete && a.chat.tasks.can_continue());
        if i==0 { assert!(reply.to_lowercase().contains("red")); }
        else {
            assert!(reply.contains("IVORY-617"));
            let session=a.chat.gemini.as_ref().unwrap();
            assert!(session.usage().1>0);
            let saved=crate::json::Json::parse(&session.snapshot()).unwrap();
            let h=crate::history::History::gemini(&crate::gemini::Session::load(&saved).unwrap(),&dir);
            assert_eq!(h.images.len(),1);
            assert_eq!(h.questions.len(),2);
            assert!(h.rows.iter().filter(|r|r.text.contains("秒") && r.text.contains("完成")).count()>=2);
        }
    }
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
    std::fs::remove_file(dir.join("code.txt")).unwrap();
    let _=std::fs::remove_dir(dir);
}

#[test]
fn preview_image_and_text_in_native_window() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    let resize=|width,height| unsafe { SetWindowPos(hwnd,None,0,0,width,height,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); };
    app.switch(true);
    app.paste_text("fn main() {\r\n    println!(\"你好，Deckline 😀\");\r\n}\r\n".repeat(200)).unwrap();
    let image=std::thread::spawn(||decode("纯色.png".into(),solid())).join().unwrap().unwrap();
    app.files.add(vec![image]).unwrap();
    let (prompt,summary)=app.files.prepare(&app.draft.text()).unwrap();
    assert!(summary.starts_with(&prompt.text) && summary.contains("纯色.png"));
    assert!(!summary.contains(PREFIX));
    let mut history=History::default();
    history.begin_with_images(&summary,"Codex",prompt.images.clone());
    assert!(history.rows[1].text.contains("600 行"));
    assert_eq!(history.outputs[&1].original(),Some(prompt.text.as_str()));
    assert_eq!(history.images.len(),1);
    assert!(prompt.images[0].starts_with("data:image/png;base64,iVBOR"));
    resize(566,490);
    app.draw(hwnd).unwrap();
    assert!(matches!(&app.files.thumbnail,Some((1,Some(_)))));
    assert!(!app.files.open());
    app.click_file(100.,550.);
    assert!(app.files.open());
    app.draw(hwnd).unwrap();
    app.click_file(25.,550.);
    resize(800,520);
    app.draw(hwnd).unwrap();
    assert!(app.files.thumbnail.is_none());
    let r=app.files.reader.as_mut().unwrap();
    r.find("你好".into(),false);
    while r.searching() { r.search_slice(); }
    assert_eq!(r.selected(),"你好");
    app.event(hwnd,WM_KEYDOWN,WPARAM(0x1b),LPARAM(0));
    assert!(!app.files.open());
    resize(1130,600);
    app.draw(hwnd).unwrap();
    app.click_file(520.,550.);
    assert_eq!(app.files.items.len(),1);
    assert!(app.draft.text().is_empty());
    assert_eq!(app.files.prepare("").unwrap().0.images.len(),1);
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn unsent_modes_have_separate_attachments() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.fresh(true);
    app.paste_text("临时".repeat(510)).unwrap();
    app.review_thread();
    assert!(app.files.empty() && app.draft.text().is_empty());
    app.paste_text("逐次".repeat(520)).unwrap();
    app.fresh(false);
    assert!(app.files.empty() && app.draft.text().is_empty());
    app.fresh(true);
    assert_eq!(app.files.prepare(&app.draft.text()).unwrap().0.text,"临时".repeat(510));
    app.review_thread();
    assert_eq!(app.files.prepare(&app.draft.text()).unwrap().0.text,"逐次".repeat(520));
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn dropped_files_are_snapshots_even_after_switching() {
    use std::os::windows::ffi::OsStrExt;
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    let dir=std::env::temp_dir().join(format!("deckline-drop-{}",std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let a=dir.join("示例.txt");
    let b=dir.join("test.bmp");
    std::fs::write(&a,"测试原文").unwrap();
    std::fs::write(&b,solid()).unwrap();
    let names:Vec<_>=a.as_os_str().encode_wide().chain([0]).chain(b.as_os_str().encode_wide()).chain([0,0]).collect();
    unsafe {
        // DROPFILES 的 fWide 为真，后接以双零结尾的完整文件名列表。
        let mem=GlobalAlloc(GMEM_MOVEABLE|GMEM_ZEROINIT,20+names.len()*2).unwrap();
        let ptr=GlobalLock(mem).cast::<u8>();
        assert!(!ptr.is_null());
        *ptr=20;
        *ptr.add(16)=1;
        std::ptr::copy_nonoverlapping(names.as_ptr(),ptr.add(20).cast(),names.len());
        let _=GlobalUnlock(mem);
        app.event(hwnd,WM_DROPFILES,WPARAM(mem.0 as usize),LPARAM(0));
    }
    assert!(app.files.prepare("").is_err());
    app.switch(true);
    assert!(app.files.empty());
    app.switch(false);
    let start=Instant::now();
    while app.files.incoming.is_some() {
        assert!(start.elapsed()<Duration::from_secs(5));
        app.poll_files();
        std::thread::yield_now();
    }
    std::fs::remove_file(a).unwrap();
    std::fs::remove_file(b).unwrap();
    std::fs::remove_dir(&dir).unwrap();
    let (prompt,_)=app.files.prepare("").unwrap();
    assert!(prompt.text.contains("测试原文") && !prompt.text.contains(&dir.to_string_lossy().to_string()));
    assert_eq!(prompt.images.len(),1);
    app.click_file(350.,550.);
    app.draw(hwnd).unwrap();
    assert!(matches!(&app.files.thumbnail,Some((1,Some(_)))));
    app.trial(hwnd);
    assert_eq!(app.reader.history.images.len(),1);
    assert!(app.files.empty());
    app.draw(hwnd).unwrap();
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
#[ignore = "仅在显式允许时，用生成的图片和文字验证临时只读会话"]
fn live_picture_and_text() {
    use crate::codex::{Client,Event};
    if std::env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
    let mut files=Attachments::default();
    files.add(vec![decode("test.bmp".into(),solid()).unwrap(),
        decode("check.txt".into(),"验证码为 57291".as_bytes().to_vec()).unwrap()]).unwrap();
    let (prompt,_)=files.prepare("不要调用工具。请回复图片的主要颜色（中文一个字）和文件里验证码的五位数字。").unwrap();
    let client=Client::start();
    assert!(client.send(prompt,true,crate::codex::Access::Read,None));
    let mut output=String::new();
    loop {
        match client.events.recv_timeout(Duration::from_secs(100)).unwrap() {
            Event::Ready { model,.. }=>eprintln!("model={model}"),
            Event::Text(text)=>output.push_str(&text),
            Event::Done=>break,
            Event::Closed(err)|Event::Failed(err)=>panic!("{err}"),
            _=>{}
        }
    }
    client.shutdown();
    assert!(output.contains('红') && output.contains("57291"),"{output}");
}

#[test]
fn multi_attachment_bar_keeps_regions_apart_and_blank_clicks_harmless() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.paste_text("第一段".repeat(400)).unwrap();
    app.paste_text("第二段".repeat(400)).unwrap();
    assert_eq!(app.files.items.len(),2);
    for w in [560.,700.,1130.] {
        let (top,second)=app.files.rows();
        let second=second.unwrap();
        // 按钮行与「清空全部」行不重叠，都在附件条内且留有底边距。
        assert!(top+28.<=second && second+28.<=app.file_bar()-6.);
        let controls=app.files.controls(w);
        for (i,a) in controls.iter().enumerate() {
            for b in &controls[i+1..] {
                let apart=a[0]+a[2]<=b[0] || b[0]+b[2]<=a[0] || a[1]+a[3]<=b[1] || b[1]+b[3]<=a[1];
                assert!(apart,"{w} {a:?} {b:?}");
            }
        }
        for (_,x,span) in app.files.slots(w) { assert!(x>=app.files.content_left(w) && x+span<=w-222.); }
        // 移除按钮上方、清空按钮之间的空白都不会删掉附件。
        app.file_action(w-50.,1.,w);
        app.file_action(w-130.,second+10.,w);
        // 紧贴移除按钮四边外侧的点（含原先多算的上 2、下 2、右缘）都不删除。
        for (x,y) in [(w-50.,top-1.),(w-50.,top-0.5),(w-50.,top+28.),(w-50.,top+29.),(w-16.,top+10.),(w-93.,top+10.),(w-50.,second-1.)] {
            assert_ne!(app.files.hit(w,x,y),Some(super::preview::Hit::Remove),"{w} {x} {y}");
            app.file_action(x,y,w);
            assert_eq!(app.files.items.len(),2,"{w} {x} {y}");
        }
        // 绘制矩形的四角内侧都算命中，与悬停反馈同一份矩形。
        for (x,y) in [(w-92.,top),(w-16.1,top+27.9)] { assert_eq!(app.files.hit(w,x,y),Some(super::preview::Hit::Remove)); }
        assert!(controls.contains(&[w-92.,top,76.,28.]));
        // 窄栏缩略图让位给文字：说明区至少 120 DIP。
        let thumb=super::preview::thumb_room(w);
        assert!(w-222.-(if thumb>0. { 72.+thumb } else { 62. })>=120.,"{w}");
    }
    let (top,_)=app.files.rows();
    app.file_action(448.-54.,top+10.,448.);
    assert_eq!(app.files.items.len(),1);
    app.paste_text("第三段".repeat(400)).unwrap();
    app.file_action(600.,app.files.rows().1.unwrap()+10.,640.);
    assert!(app.files.empty());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
