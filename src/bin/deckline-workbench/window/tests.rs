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
#[ignore = "用 release 单独跑，避免并行测试干扰计时"]
fn scroll_and_type() {
    let hwnd = create().unwrap();
    let mut app = App::new(hwnd).unwrap();
    let start = Instant::now();
    app.reader = Reader::new(History::demo(10_000));
    eprintln!("10000 rounds generated in {:?}",start.elapsed());
    app.search = true;
    app.draw(hwnd).unwrap();
    eprintln!("window={:?} scale={}", app.size,app.scale);
    for count in [0,8,0,8] {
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
        app.reader.jump(0);
        let t = Instant::now();
        for i in 0..220 {
            let now = Instant::now();
            app.reader.scroll(78.);
            app.draw(hwnd).unwrap();
            app.gfx.finish().unwrap();
            if i>=20 { scroll.push(now.elapsed().as_micros()); }
            let now = Instant::now();
            let code = if i%2 == 0 { '输' as usize } else { 8 };
            assert!(app.event(hwnd,WM_CHAR,WPARAM(code),LPARAM(0)));
            app.draw(hwnd).unwrap();
            app.gfx.finish().unwrap();
            if i>=20 { typing.push(now.elapsed().as_micros()); }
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
