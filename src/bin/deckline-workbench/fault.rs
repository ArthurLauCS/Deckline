//! 故障记录。界面和后台的 panic、长时间无响应、画面重建都写进 Deckline\Workbench\Logs，出问题后能查到原因。
//! 界面线程的 panic 只作废当前这条消息，不带走整个窗口，也不影响其他会话。
use std::{fs,io::{Seek,Write},panic::{AssertUnwindSafe,catch_unwind},path::PathBuf,sync::Mutex,time::{Duration,Instant}};

const LIMIT:u64=512*1024;
static FILE:Mutex<Option<fs::File>>=Mutex::new(None);
static RECENT:Mutex<Vec<Instant>>=Mutex::new(Vec::new());

pub fn folder()->Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute()).map(|p|p.join("Deckline/Workbench/Logs"))
}

/// 本机时间，到毫秒。
pub fn stamp()->String {
    let t=unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",t.wYear,t.wMonth,t.wDay,t.wHour,t.wMinute,t.wSecond,t.wMilliseconds)
}

/// Unix 秒换成本机时间。
pub fn local_time(seconds:u64)->Option<windows::Win32::Foundation::SYSTEMTIME> {
    use windows::Win32::{Foundation::{FILETIME,SYSTEMTIME},System::Time::{FileTimeToSystemTime,SystemTimeToTzSpecificLocalTime}};
    let ticks=seconds.saturating_add(11_644_473_600).saturating_mul(10_000_000);
    let ft=FILETIME { dwLowDateTime:ticks as u32,dwHighDateTime:(ticks>>32) as u32 };
    let (mut utc,mut local)=(SYSTEMTIME::default(),SYSTEMTIME::default());
    unsafe { FileTimeToSystemTime(&ft,&mut utc).ok()?; SystemTimeToTzSpecificLocalTime(None,&utc,&mut local).ok()?; }
    Some(local)
}

/// 打开本进程的记录文件，并在 panic 时写下位置和调用栈。超过 512 KB 时上一份改名保留。
pub fn install(process:&str) {
    if let Some(dir)=folder() && fs::create_dir_all(&dir).is_ok() {
        let path=dir.join(format!("{process}.log"));
        if fs::metadata(&path).is_ok_and(|m|m.len()>LIMIT) { let _=fs::rename(&path,dir.join(format!("{process}.old.log"))); }
        *FILE.lock().unwrap_or_else(|e|e.into_inner())=fs::OpenOptions::new().create(true).append(true).open(path).ok();
    }
    std::panic::set_hook(Box::new(|info|{
        let text=info.payload().downcast_ref::<&str>().map(|s|(*s).to_owned()).or_else(||info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let place=info.location().map(|l|format!("{}:{}",l.file(),l.line())).unwrap_or_default();
        let thread=std::thread::current().name().unwrap_or("未命名线程").to_owned();
        note(&format!("panic · {thread} · {place} · {}\n{}",redact(&text),std::backtrace::Backtrace::force_capture()));
        let mut recent=RECENT.lock().unwrap_or_else(|e|e.into_inner());
        recent.retain(|t|t.elapsed()<Duration::from_secs(10));
        recent.push(Instant::now());
    }));
}

/// 标准库的越界提示会带上原字符串，反引号之后可能是对话内容，不写进日志。
fn redact(text:&str)->String {
    let head=text.split('`').next().unwrap_or("").trim_end();
    let mut out=head.chars().take(300).collect::<String>();
    if out.len()<text.trim_end().len() { out.push('…'); }
    out
}

pub fn note(text:&str) {
    let mut file=FILE.lock().unwrap_or_else(|e|e.into_inner());
    let Some(file)=file.as_mut() else { return };
    if file.stream_position().is_ok_and(|n|n>LIMIT*4) { return }
    let _=writeln!(file,"{} [{}] {text}",stamp(),std::process::id());
}

/// 运行一段界面代码。panic 时已由钩子记录，这里只交回 None。
pub fn caught<T>(run:impl FnOnce()->T)->Option<T> { catch_unwind(AssertUnwindSafe(run)).ok() }

/// 十秒内连续出错的次数。每次都能恢复但停不下来时，由调用方保存现场并重开。
pub fn storm()->usize {
    RECENT.lock().unwrap_or_else(|e|e.into_inner()).iter().filter(|t|t.elapsed()<Duration::from_secs(10)).count()
}

#[test]
fn unix_seconds_become_local_time() {
    // 时区只差整刻钟，分秒和日期附近的那一天都能核对。
    let t=local_time(1_796_094_245).unwrap();
    assert!((t.wYear,t.wMonth)==(2026,11) && t.wDay==30 || (t.wYear,t.wMonth,t.wDay)==(2026,12,1),"{t:?}");
    assert_eq!((t.wMinute%15,t.wSecond),(4,5));
}

#[test]
fn log_keeps_the_place_but_never_the_quoted_conversation() {
    assert_eq!(redact("byte index 4 is not a char boundary; it is inside '好' (bytes 3..6) of `私密内容`"),"byte index 4 is not a char boundary; it is inside '好' (bytes 3..6) of…");
    assert_eq!(redact("index out of bounds: the len is 80 but the index is 80"),"index out of bounds: the len is 80 but the index is 80");
    assert_eq!(caught(||1),Some(1));
    assert_eq!(caught(||->i32 { std::panic::resume_unwind(Box::new(())) }),None);
}
