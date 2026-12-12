use super::*;
use std::time::Duration;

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
fn preview_image_and_text_in_native_window() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    let resize=|width,height| unsafe { SetWindowPos(hwnd,None,0,0,width,height,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); };
    app.switch(true);
    app.paste_text("fn main() {\r\n    println!(\"你好，Deckline 😀\");\r\n}\r\n".repeat(200)).unwrap();
    let image=std::thread::spawn(||decode("纯色.png".into(),solid())).join().unwrap().unwrap();
    app.files.add(vec![image]).unwrap();
    let (prompt,summary)=app.files.prepare(&app.draft.text()).unwrap();
    assert!(summary.contains("600 行") && summary.contains("纯色.png"));
    assert!(prompt.images[0].starts_with("data:image/png;base64,iVBOR"));
    resize(566,490);
    app.click_file(100.,550.);
    assert!(app.files.open());
    app.draw(hwnd).unwrap();
    app.click_file(25.,550.);
    resize(800,520);
    app.draw(hwnd).unwrap();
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
    assert!(client.send(prompt,true,false,None));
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
