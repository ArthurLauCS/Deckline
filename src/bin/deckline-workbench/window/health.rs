//! 界面体检。一条后台线程每秒问一次主窗口，超过 3 秒没有回应就记下卡在哪条消息、停在哪段代码；
//! 每 10 秒再看一次可用内存和桌面合成器：内存快用完时先提醒，合成器重启后通知界面重建画面。
use super::*;
use std::sync::{Mutex,atomic::{AtomicU32,Ordering::Relaxed}};
use windows::Win32::System::{Memory,Diagnostics::{Debug::*,ToolHelp::*},ProcessStatus::*,SystemInformation::*,Threading::*};

/// 可提交内存少于这个数时，系统和绘图设备随时可能申请失败。
const LOW:u64=1536<<20;
/// 界面正在处理的消息，只用来写记录。
pub(super) static MESSAGE:AtomicU32=AtomicU32::new(0);
static WARNING:Mutex<Option<String>>=Mutex::new(None);

pub(super) fn warning()->Option<String> { WARNING.lock().unwrap_or_else(|e|e.into_inner()).take() }

struct Thread(HANDLE);
unsafe impl Send for Thread {}

pub(super) fn watch(frame:HWND) {
    let Ok(ui)=(unsafe { OpenThread(THREAD_SUSPEND_RESUME|THREAD_GET_CONTEXT|THREAD_QUERY_INFORMATION,false,GetCurrentThreadId()) }).map(Thread) else { return };
    let frame=frame.0 as usize;
    let _=std::thread::Builder::new().name("health".into()).spawn(move ||{
        let ui=ui;
        let frame=HWND(frame as _);
        let ping=|ms|unsafe { SendMessageTimeoutW(frame,WM_NULL,WPARAM(0),LPARAM(0),SMTO_NORMAL,ms,None).0!=0 };
        let alive=||unsafe { IsWindow(Some(frame)).as_bool() };
        let mut composer=processes().0;
        let mut warned:Option<Instant>=None;
        for round in 1u32.. {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let begin=Instant::now();
            if !ping(3000) {
                if !alive() { return }
                crate::fault::note(&format!("界面 3 秒没有回应 · 消息 0x{:x}\n{}",MESSAGE.load(Relaxed),places(&unsafe { stack(ui.0) })));
                while !ping(1000) { if !alive() { return } }
                crate::fault::note(&format!("界面恢复回应，共停了 {:.1} 秒",begin.elapsed().as_secs_f32()));
            } else if begin.elapsed().as_millis()>=400 {
                crate::fault::note(&format!("界面响应慢 · {} 毫秒 · 消息 0x{:x}",begin.elapsed().as_millis(),MESSAGE.load(Relaxed)));
            }
            if round%10!=0 { continue }
            let free=free_memory();
            let (now,top)=processes();
            if composer!=0 && now!=0 && now!=composer {
                crate::fault::note("桌面合成器已重启，重建画面");
                unsafe { let _=PostMessageW(Some(frame),workspace::revive::REVIVE,WPARAM(0),LPARAM(0)); }
            }
            if now!=0 { composer=now; }
            if free<LOW && warned.is_none_or(|t|t.elapsed().as_secs()>=600) {
                warned=Some(Instant::now());
                let text=low_hint(free,&top);
                crate::fault::note(&text);
                *WARNING.lock().unwrap_or_else(|e|e.into_inner())=Some(text);
                unsafe { let _=PostMessageW(Some(frame),workspace::revive::REVIVE,WPARAM(1),LPARAM(0)); }
            }
        }
    });
}

fn low_hint(free:u64,(name,used):&(String,u64))->String {
    let gb=|n:u64|format!("{:.1} GB",n as f64/(1u64<<30) as f64);
    crate::language::tr("电脑内存快用完了，只剩 {free}。{name} 占了 {used}，请先关掉它，否则窗口可能卡住。","Memory is almost full: {free} left. {name} uses {used}. Close it to avoid freezes.")
        .replace("{free}",&gb(free)).replace("{name}",name).replace("{used}",&gb(*used))
}

fn free_memory()->u64 {
    let mut m=MEMORYSTATUSEX { dwLength:size_of::<MEMORYSTATUSEX>() as u32,..Default::default() };
    if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() { m.ullAvailPageFile } else { u64::MAX }
}

/// 合成器的进程号，和占用内存最多的程序（同名进程合计）。
fn processes()->(u32,(String,u64)) {
    let mut composer=0;
    let mut used=std::collections::HashMap::<String,u64>::new();
    unsafe {
        let Ok(list)=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0) else { return Default::default() };
        let mut e=PROCESSENTRY32W { dwSize:size_of::<PROCESSENTRY32W>() as u32,..Default::default() };
        let mut more=Process32FirstW(list,&mut e).is_ok();
        while more {
            let len=e.szExeFile.iter().position(|&c|c==0).unwrap_or(0);
            let name=String::from_utf16_lossy(&e.szExeFile[..len]);
            if name.eq_ignore_ascii_case("dwm.exe") { composer=e.th32ProcessID; }
            if let Ok(process)=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,false,e.th32ProcessID) {
                let mut m=PROCESS_MEMORY_COUNTERS::default();
                if GetProcessMemoryInfo(process,&mut m,size_of_val(&m) as u32).is_ok() { *used.entry(name).or_default()+=m.PagefileUsage as u64; }
                let _=CloseHandle(process);
            }
            more=Process32NextW(list,&mut e).is_ok();
        }
        let _=CloseHandle(list);
    }
    (composer,used.into_iter().max_by_key(|(_,n)|*n).map(|(n,v)|(n.trim_end_matches(".exe").to_owned(),v)).unwrap_or_default())
}

const DEPTH:usize=40;

/// 暂停界面线程，抄下调用栈再放行。暂停期间不申请内存，避免对方正拿着堆锁时互相等待。
unsafe fn stack(thread:HANDLE)->[u64;DEPTH] {
    #[repr(align(16))]
    struct Aligned(CONTEXT);
    let mut out=[0;DEPTH];
    unsafe {
        let mut c=Aligned(CONTEXT { ContextFlags:CONTEXT_FULL_AMD64,..Default::default() });
        if SuspendThread(thread)==u32::MAX { return out }
        let mut area=Memory::MEMORY_BASIC_INFORMATION::default();
        if GetThreadContext(thread,&mut c.0).is_ok() && Memory::VirtualQuery(Some(c.0.Rsp as _),&mut area,size_of_val(&area))!=0 {
            let end=area.BaseAddress as u64+area.RegionSize as u64;
            for slot in &mut out {
                if c.0.Rip==0 || c.0.Rsp+64>end { break }
                *slot=c.0.Rip;
                let mut base=0;
                let entry=RtlLookupFunctionEntry(c.0.Rip,&mut base,None);
                if entry.is_null() {
                    c.0.Rip=*(c.0.Rsp as *const u64);
                    c.0.Rsp+=8;
                } else {
                    let (mut data,mut frame)=(std::ptr::null_mut(),0);
                    let rip=c.0.Rip;
                    RtlVirtualUnwind(RTL_VIRTUAL_UNWIND_HANDLER_TYPE(0),base,rip,entry,&mut c.0,&mut data,&mut frame,None);
                }
            }
        }
        ResumeThread(thread);
    }
    out
}

/// 地址换成“模块+偏移”，拿着同版本的符号文件就能还原到行。
fn places(stack:&[u64])->String {
    use windows::Win32::System::LibraryLoader::*;
    stack.iter().take_while(|&&a|a!=0).map(|&address|unsafe {
        let mut module=HMODULE::default();
        let mut name=[0u16;260];
        let flags=GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS|GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        if GetModuleHandleExW(flags,windows::core::PCWSTR(address as _),&mut module).is_err() { return format!("  0x{address:x}") }
        let n=GetModuleFileNameW(Some(module),&mut name) as usize;
        let path=String::from_utf16_lossy(&name[..n]);
        format!("  {}+0x{:x}",path.rsplit('\\').next().unwrap_or(""),address-module.0 as u64)
    }).collect::<Vec<_>>().join("\n")
}

#[test]
fn a_stuck_window_thread_reports_where_it_stopped() {
    let (tx,rx)=std::sync::mpsc::channel();
    let (done,wait)=std::sync::mpsc::channel::<()>();
    let worker=std::thread::spawn(move ||{
        tx.send(unsafe { GetCurrentThreadId() }).unwrap();
        let _=wait.recv();
    });
    let id=rx.recv().unwrap();
    let thread=unsafe { OpenThread(THREAD_SUSPEND_RESUME|THREAD_GET_CONTEXT|THREAD_QUERY_INFORMATION,false,id) }.unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    let text=places(&unsafe { stack(thread) });
    done.send(()).unwrap();
    worker.join().unwrap();
    unsafe { let _=CloseHandle(thread); }
    assert!(text.contains("ntdll.dll+0x"),"{text}");
    assert!(text.lines().filter(|l|l.contains("deckline")).count()>=2,"{text}");
}

#[test]
fn low_memory_hint_names_the_biggest_program() {
    let (composer,(name,used))=processes();
    assert_ne!(composer,0);
    assert!(!name.is_empty() && used>0);
    assert!(free_memory()>0);
    assert_eq!(low_hint(1<<30,&("RobloxStudioBeta".into(),11<<30)),"电脑内存快用完了，只剩 1.0 GB。RobloxStudioBeta 占了 11.0 GB，请先关掉它，否则窗口可能卡住。");
}
