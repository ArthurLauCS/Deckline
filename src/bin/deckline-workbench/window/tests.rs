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

pub(super) fn report(label: &str, mut samples: Vec<u128>) {
    samples.sort_unstable();
    let n = samples.len();
    eprintln!("{label} n={n} median={}us p95={}us p99={}us max={}us >16.7ms={}",
        samples[n/2],samples[n*95/100],samples[n*99/100],samples[n-1],samples.iter().filter(|&&t| t>16_667).count());
}

#[test]
#[ignore = "本机真实临时只读会话，四路同时生成、切换、输入、滚动和空闲资源复测"]
fn live_workbench_parallel() {
    if std::env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
    use resources::Processes;
    let count=std::env::var("DECKLINE_STREAMS").ok().and_then(|s|s.parse::<usize>().ok()).unwrap_or(4).clamp(2,8);
    let idle=std::env::var("DECKLINE_IDLE_SECONDS").ok().and_then(|s|s.parse::<u64>().ok()).unwrap_or(5);
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.draw(hwnd).unwrap();
    let codes:Vec<_>=(0..count).map(|i|format!("DL{}",85270+i)).collect();
    let mib=|s:&Processes|s.bytes as f64/1048576.;
    let mut pid=0;
    for round in 0..2 {
        let start=Instant::now();
        for (i,code) in codes.iter().enumerate() {
            if round==0 {
                if i>0 { app.create_slot(); }
                app.fresh(true);
                app.draft.replace(&format!("不要使用工具。请记住本会话的代号 {code}，第一行只输出代号，然后逐行输出从 1 到 60 的数字。"));
            } else {
                app.select_slot(i);
                assert_eq!(app.draft.text(),format!("草稿{i}"));
                app.draft.replace("禁止调用工具，单独回复上轮我给你的会话代号。");
            }
            app.submit(hwnd);
            assert!(app.chat.busy,"{}",app.info);
            app.draft.replace(&format!("草稿{i}"));
        }
        let mut peak=0usize;
        let (mut scroll,mut typing,mut switching)=(Vec::new(),Vec::new(),Vec::new());
        let mut frames=0;
        let mut samples=Vec::new();
        loop {
            assert!(start.elapsed()<Duration::from_secs(150));
            app.event(hwnd,WM_TIMER,WPARAM(chat::POLL),LPARAM(0));
            let chats=std::iter::once(&app.chat).chain(app.sessions.others.iter());
            let live=chats.clone().filter(|c|c.generating()).count();
            peak=peak.max(live);
            if !chats.clone().any(|c|c.polling()) { break }
            pid=app.chat.client.as_ref().unwrap().pid();
            if frames%50==0 && pid!=0 {
                assert!(chats.clone().all(|c|c.client.as_ref().unwrap().pid()==pid));
                samples.push(Processes::tree(pid).unwrap());
            }
            if live>=2 {
                if frames%5==0 {
                    let t=Instant::now();
                    app.cycle(false);
                    app.draw(hwnd).unwrap();
                    app.gfx.finish().unwrap();
                    switching.push(t.elapsed().as_micros());
                }
                let expected=format!("草稿{}",app.sessions.active);
                assert_eq!(app.draft.text(),expected);
                let t=Instant::now();
                app.draft.insert("输");
                app.draw(hwnd).unwrap();
                app.gfx.finish().unwrap();
                typing.push(t.elapsed().as_micros());
                assert_eq!(app.draft.text(),format!("{expected}输"));
                unsafe { SendMessageW(app.draft.hwnd,WM_CHAR,Some(WPARAM(8)),None); }
                let t=Instant::now();
                app.reader.scroll(if frames%2==0 { -78. } else { 78. });
                app.draw(hwnd).unwrap();
                app.gfx.finish().unwrap();
                scroll.push(t.elapsed().as_micros());
            }
            frames+=1;
            thread::sleep(Duration::from_millis(16));
        }
        eprintln!("round={round} active={peak} elapsed={:?} app={:.1}MiB tree_peak={:.1}MiB",start.elapsed(),mib(&Processes::app()),samples.iter().map(mib).fold(0.,f64::max));
        assert!(peak>=2);
        for (label,times) in [("switch",switching),("type",typing),("scroll",scroll)] { if !times.is_empty() { report(label,times); } }
        let mut ids=std::collections::HashSet::new();
        for (i,code) in codes.iter().enumerate() {
            app.select_slot(i);
            assert!(ids.insert(app.chat.id.clone()) && !app.chat.id.is_empty());
            let rows=&app.reader.history.rows;
            let last=rows.iter().rposition(|r|r.kind==history::Kind::Answer).unwrap();
            let output=copy_rows(&rows[last+1..]);
            assert!(output.contains(code) && !codes.iter().any(|s|s!=code && output.contains(s)),"会话 {i} · {}",app.chat.status);
            assert_eq!(app.draft.text(),format!("草稿{i}"));
        }
        let first=Processes::tree(pid).unwrap();
        let before=Processes::app();
        let wait=if round==0 { idle } else { 2 };
        thread::sleep(Duration::from_secs(wait));
        let last=Processes::tree(pid).unwrap();
        let after=Processes::app();
        eprintln!("idle={wait}s app={:.1}->{:.1}MiB cpu={:.3}s tree={} {:.1}->{:.1}MiB cpu={:.3}s",mib(&before),mib(&after),after.seconds(&before),last.count,mib(&first),mib(&last),last.seconds(&first));
    }
    let limit=Instant::now()+std::time::Duration::from_secs(2);
    for c in &mut app.sessions.others { c.shutdown(limit); }
    app.chat.shutdown(limit);
    assert!(Processes::tree(pid).is_none());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn expanded_tool_uses_async_details_and_copies_soft_wraps_without_extra_breaks() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    let body="长输出😀".repeat(2400);
    let wire=format!(r#"{{"method":"item/completed","params":{{"item":{{"type":"commandExecution","id":"x","command":"cargo test","exitCode":1,"status":"failed","aggregatedOutput":"{body}"}}}}}}"#);
    let item=crate::json::Json::parse(&wire).unwrap().get("params").get("item").clone();
    let mut op=history::operation::Operation::new(item,true).unwrap();
    op.pack(&wire);
    let mut h=History::default();
    h.operation(op);
    app.reader=Reader::new(h);
    app.draw(hwnd).unwrap();
    let header=((app.header_height()+18.)*app.scale) as isize;
    // 宽窗单栏时正文限宽居中，按正文实际左缘与宽度取点。
    let (left,width)=app.reader.column();
    app.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),LPARAM((header<<16)|(((left+60.)*app.scale) as isize)));
    app.draw(hwnd).unwrap();
    let y=((app.header_height()+36.+18.)*app.scale) as isize;
    let right=left+width-12.;
    // 在写入系统剪贴板之前核对完整内容，不覆盖用户剪贴板。
    let copy=LPARAM((y<<16)|((right-80.)*app.scale) as isize);
    app.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),copy);
    let Ok(Ok(Detail::Copy(text)))=app.details.take().unwrap().recv_timeout(Duration::from_secs(5)) else { panic!() };
    assert!(text.ends_with(&body));
    let x=((right-30.)*app.scale) as isize;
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
