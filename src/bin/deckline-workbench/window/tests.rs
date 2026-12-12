//! 用隐藏的原生窗口测到绘图设备完成，不包括显示器扫描和输入法时间。
use super::*;
use std::{time::Duration, thread, sync::{Arc, atomic::{AtomicBool, Ordering}}};

#[test]
#[ignore = "仅在设置本地记录路径时手动验证，不输出原文"]
fn local_record() {
    let file = std::env::var_os("DECKLINE_REPLAY").unwrap();
    let start = Instant::now();
    let h = history::read(&PathBuf::from(file),&AtomicBool::new(false)).unwrap();
    eprintln!("read={:?} prompts={} calls={} pairs={} invalid={} rows={}",start.elapsed(),h.questions.len(),h.calls,h.paired,h.invalid,h.rows.len());
    assert!(!h.questions.is_empty());
    let t = Instant::now();
    for output in h.outputs.values() { assert!(!output.load().unwrap().is_empty()); }
    eprintln!("verified {} lazy outputs in {:?}",h.outputs.len(),t.elapsed());
    let hwnd = create().unwrap();
    let mut app = App::new(hwnd).unwrap();
    app.reader = Reader::new(h);
    let t = Instant::now();
    app.draw(hwnd).unwrap();
    app.gfx.finish().unwrap();
    eprintln!("first draw={:?}",t.elapsed());
    let t = Instant::now();
    app.reader.start_search("不存在的匹配项-527a-test".into());
    let mut times = Vec::new();
    while app.reader.searching() {
        let tick = Instant::now();
        assert_ne!(app.reader.search_slice(),Some(true));
        times.push(tick.elapsed().as_micros());
    }
    eprintln!("full search CPU work={:?}",t.elapsed());
    report("search slices", times);
    app.reader.tail();
    app.draw(hwnd).unwrap();
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

fn report(label: &str, mut samples: Vec<u128>) {
    samples.sort_unstable();
    let n = samples.len();
    eprintln!("{label} n={n} median={}us p95={}us p99={}us max={}us >16.7ms={}",
        samples[n/2],samples[n*95/100],samples[n*99/100],samples[n-1],samples.iter().filter(|&&t| t>16_667).count());
}

#[test]
fn expanded_tool_uses_async_details_and_copies_soft_wraps_without_extra_breaks() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    let body="长输出😀".repeat(2400);
    let wire=format!(r#"{{"method":"item/completed","params":{{"item":{{"type":"commandExecution","id":"x","command":"cargo test","exitCode":1,"status":"failed","aggregatedOutput":"{body}"}}}}}}"#);
    let item=crate::json::Json::parse(&wire).unwrap().get("params").get("item").clone();
    let mut op=history::operation::Operation::new(item.into(),Default::default(),true).unwrap();
    op.pack(&wire);
    let mut h=History::default();
    h.operation(op);
    app.reader=Reader::new(h);
    app.draw(hwnd).unwrap();
    let y=(HEADER+15.) as isize;
    let x=(app.reader.nav+40.) as isize;
    let click=LPARAM((y<<16)|x);
    app.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),click);
    let start=Instant::now();
    while app.details.is_some() {
        assert!(start.elapsed()<Duration::from_secs(5));
        app.event(hwnd,DETAIL,WPARAM(0),LPARAM(0));
        thread::yield_now();
    }
    assert!(app.reader.is_expanded(0));
    app.draw(hwnd).unwrap();
    assert!(copy_rows(app.reader.history.rows[0].details.as_ref().unwrap()).ends_with(&body));
    app.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),click);
    assert!(!app.reader.is_expanded(0));
    assert!(app.reader.history.rows[0].details.as_ref().unwrap().is_empty());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
#[ignore = "单独用 release 验证整段插入耗时，不访问系统剪贴板"]
fn paste_cost() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.draw(hwnd).unwrap();
    let text="验证代码 let message = \"中文😀\";\r\n".repeat(1500);
    let mut samples=Vec::new();
    let mut folded=Vec::new();
    for _ in 0..12 {
        app.draft.clear();
        app.files=Default::default();
        let start=Instant::now();
        app.draft.insert(&text);
        samples.push(start.elapsed().as_micros());
        assert_eq!(app.draft.text(),text);

        app.draft.clear();
        let input=text.clone();
        let start=Instant::now();
        app.paste_text(input).unwrap();
        folded.push(start.elapsed().as_micros());
        let draft=app.draft.text();
        assert!(draft.contains("1500 行"));
        assert_eq!(app.files.prepare(&draft).unwrap().0.text,text);
    }
    eprintln!("min native={}us folded={}us",samples.iter().min().unwrap(),folded.iter().min().unwrap());
    report("native",samples);
    report("folded",folded);
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn fresh_session_and_saved_notes_remain_separate() {
    let hwnd = create().unwrap();
    let mut app = App::new(hwnd).unwrap();
    app.switch(true);
    app.draft.replace("未发送的新会话草稿");
    app.change_thread("one".into(),"test".into(),History::demo(8),false);
    app.draft.replace("会话一草稿");
    app.search.replace("会话一搜索");
    app.change_thread("two".into(),"test".into(),History::demo(3),false);
    assert_eq!(app.draft.text(),"");
    assert_eq!(app.search.text(),"");
    app.change_thread("one".into(),"test".into(),History::demo(8),false);
    assert_eq!(app.draft.text(),"会话一草稿");
    assert_eq!(app.search.text(),"会话一搜索");
    app.fresh(false);
    assert!(app.reader.history.questions.is_empty());
    assert_eq!(app.draft.text(),"未发送的新会话草稿");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn switching_modes_keeps_both_drafts_and_local_history_out_of_codex() {
    let hwnd = create().unwrap();
    let mut app = App::new(hwnd).unwrap();
    app.draw(hwnd).unwrap();
    app.draft.replace("仅本地草稿");
    app.search.replace("本地搜索");
    app.switch(true);
    assert!(app.chat.active);
    assert!(app.draft.text().is_empty() && app.search.text().is_empty());
    assert!(app.reader.history.questions.is_empty());
    assert!(app.reader.history.outputs.is_empty());
    app.draft.replace("仅 Codex 草稿");
    app.search.replace("临时会话");
    app.switch(false);
    assert_eq!(app.reader.history.questions.len(),120);
    assert_eq!(app.draft.text(),"仅本地草稿");
    assert_eq!(app.search.text(),"本地搜索");
    app.switch(true);
    assert_eq!(app.draft.text(),"仅 Codex 草稿");
    assert_eq!(app.search.text(),"临时会话");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn draft_and_search_are_independent_during_streaming() {
    let hwnd = create().unwrap();
    let mut app = App::new(hwnd).unwrap();
    app.draw(hwnd).unwrap();
    let type_text = |edit: HWND, text: &str| {
        for c in text.encode_utf16() {
            unsafe { SendMessageW(edit,WM_CHAR,Some(WPARAM(c as usize)),None); }
        }
    };
    type_text(app.draft.hwnd,"中文试发");
    assert_eq!(app.draft.text(),"中文试发");
    app.trial(hwnd);
    assert_eq!(app.draft.text(),"");
    type_text(app.draft.hwnd,"下一条草稿");
    type_text(app.search.hwnd,"99");
    app.event(hwnd,WM_KEYDOWN,WPARAM(13),LPARAM(0));
    while app.reader.searching() { app.reader.search_slice(); }
    app.draw(hwnd).unwrap();
    assert!(!app.follow);
    for _ in 0..12 { app.event(hwnd,WM_TIMER,WPARAM(REPLAY),LPARAM(0)); }
    assert_eq!(app.reader.selected(),"99");
    assert_eq!(app.draft.text(),"下一条草稿");
    assert_eq!(app.search.text(),"99");
    app.trial(hwnd);
    assert!(app.replay.is_none());
    assert_eq!(app.draft.text(),"下一条草稿");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
#[ignore = "用 release 单独跑，避免并行测试干扰计时"]
fn scroll_and_type() {
    let hwnd = create().unwrap();
    let mut app = App::new(hwnd).unwrap();
    let start = Instant::now();
    app.reader = Reader::new(History::demo(10_000));
    eprintln!("10000 rounds generated in {:?}",start.elapsed());
    app.draw(hwnd).unwrap();
    eprintln!("window={:?} scale={}", app.size,app.scale);
    for count in [0,2,4,8,16,0,16,8,4,2] {
        let stop = Arc::new(AtomicBool::new(false));
        let workers: Vec<_> = (0..count).map(|_| {
            let stop = stop.clone();
            thread::spawn(move || {
                let data = format!("{{\"role\":\"assistant\",\"content\":\"{}\"}}\n", "持续输出 mixed code 0123456789 ".repeat(64));
                let mut records = std::collections::VecDeque::new();
                let mut total = 0;
                while !stop.load(Ordering::Relaxed) {
                    records.push_back(history::parse(data.as_bytes(),None).unwrap());
                    if records.len()>512 { records.pop_front(); }
                    total += 1;
                    thread::sleep(Duration::from_millis(5));
                }
                total
            })
        }).collect();
        let (mut scroll,mut typing) = (Vec::new(),Vec::new());
        app.reader.trial("本地性能试发");
        app.reader.jump(0);
        let t = Instant::now();
        for i in 0..220 {
            let now = Instant::now();
            app.reader.scroll(78.);
            app.reader.append("前台持续输出\n",false);
            app.draw(hwnd).unwrap();
            app.gfx.finish().unwrap();
            if i>=20 { scroll.push(now.elapsed().as_micros()); }
            let now = Instant::now();
            let code = if i%2 == 0 { '输' as usize } else { 8 };
            unsafe { SendMessageW(app.draft.hwnd,WM_CHAR,Some(WPARAM(code)),None); }
            app.draw(hwnd).unwrap();
            app.gfx.finish().unwrap();
            if i>=20 { typing.push(now.elapsed().as_micros()); }
            assert_eq!(app.draft.text(),if i%2==0 { "输" } else { "" });
        }
        let seconds = t.elapsed().as_secs_f64();
        stop.store(true, Ordering::Relaxed);
        let total: usize = workers.into_iter().map(|j| j.join().unwrap()).sum();
        eprintln!("background={count} records/s={:.0} cached={}",total as f64/seconds,app.reader.cached());
        report("scroll",scroll);
        report("input",typing);
    }
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
