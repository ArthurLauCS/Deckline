//! 按需统计当前工作台和它启动的服务进程树。没有按程序名查找，避免计入其他终端。
//! 两个采样点之间已退出或无法读取的进程不计入 CPU，私有工作集不重复统计共享页。
use super::*;
use std::{collections::HashMap,sync::{Arc,atomic::{AtomicU32,Ordering}},time::Duration};
use windows::Win32::System::{Diagnostics::ToolHelp::*,ProcessStatus::*,Threading::*};

#[derive(Default)]
pub(super) struct Processes {
    pub count:usize,
    pub bytes:usize,
    skipped:usize,
    cpu:HashMap<(u32,u64),u64>,
}

fn ticks(time:FILETIME) -> u64 { u64::from(time.dwHighDateTime)<<32 | u64::from(time.dwLowDateTime) }

impl Processes {
    fn include(&mut self,pid:u32,parent:u64) -> Option<u64> {
        unsafe {
            let handle=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|PROCESS_VM_READ,false,pid).ok()?;
            let mut counters=PROCESS_MEMORY_COUNTERS_EX2 { cb:size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,..Default::default() };
            let (mut start,mut end,mut kernel,mut user)=Default::default();
            let times=GetProcessTimes(handle,&mut start,&mut end,&mut kernel,&mut user);
            let memory=K32GetProcessMemoryInfo(handle,(&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX2).cast(),counters.cb);
            let _=CloseHandle(handle);
            times.ok()?;
            let birth=ticks(start);
            if birth<parent { return None }
            if memory.as_bool() { self.bytes+=counters.PrivateWorkingSetSize; } else { self.skipped+=1; }
            self.cpu.insert((pid,birth),ticks(kernel)+ticks(user));
            self.count+=1;
            Some(birth)
        }
    }

    pub fn tree(root:u32) -> Option<Self> {
        let mut sample=Self::default();
        let created=sample.include(root,0)?;
        let mut children:HashMap<u32,Vec<u32>>=HashMap::new();
        unsafe {
            let snapshot=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0).ok()?;
            let mut entry=PROCESSENTRY32W { dwSize:size_of::<PROCESSENTRY32W>() as u32,..Default::default() };
            let mut valid=Process32FirstW(snapshot,&mut entry).is_ok();
            while valid {
                children.entry(entry.th32ParentProcessID).or_default().push(entry.th32ProcessID);
                valid=Process32NextW(snapshot,&mut entry).is_ok();
            }
            let _=CloseHandle(snapshot);
        }
        let mut queue=vec![(root,created)];
        while let Some((parent,time))=queue.pop() {
            for pid in children.remove(&parent).unwrap_or_default() {
                if let Some(birth)=sample.include(pid,time) { queue.push((pid,birth)); }
                else { sample.skipped+=1; }
            }
        }
        Some(sample)
    }

    pub fn app() -> Self {
        let mut sample=Self::default();
        sample.include(std::process::id(),0);
        let host=crate::bridge::host_pid();
        if host!=0 { sample.include(host,0); }
        sample
    }

    pub fn seconds(&self,before:&Self) -> f64 {
        self.cpu.iter().filter_map(|(key,after)|before.cpu.get(key).map(|old|after.saturating_sub(*old))).sum::<u64>() as f64/1e7
    }

    fn label(&self,before:&Self,interval:f64) -> String {
        if self.count==0 { return crate::language::tr("无法读取","Unavailable").into() }
        let cores=std::thread::available_parallelism().map_or(1,usize::from);
        let cpu=100.*self.seconds(before)/interval/cores as f64;
        let note=if self.skipped>0 { crate::language::tr(" · 部分"," · partial") } else { "" };
        format!("{} {} · {:.1} MiB · CPU {cpu:.1}%{note}",self.count,crate::language::tr("个进程","processes"),self.bytes as f64/1048576.)
    }
}

pub(super) struct Report {
    pub app:String,
    pub service:String,
}

fn measure(pid:Arc<AtomicU32>) -> Option<Report> {
    for _ in 0..30 {
        if pid.load(Ordering::Acquire)!=0 { break }
        std::thread::sleep(Duration::from_millis(100));
    }
    let id=pid.load(Ordering::Acquire);
    if id==0 { return None }
    let t=Instant::now();
    let first=Processes::tree(id)?;
    let app=Processes::app();
    std::thread::sleep(Duration::from_secs(1));
    let last=Processes::tree(id)?;
    if pid.load(Ordering::Acquire)!=id { return None }
    let dt=t.elapsed().as_secs_f64();
    Some(Report { app:Processes::app().label(&app,dt),service:last.label(&first,dt) })
}

#[derive(Default)]
pub(super) struct Sample {
    rx:Option<Receiver<Option<Report>>>,
    pub result:Option<Report>,
}

impl Sample {
    pub fn request(&mut self,hwnd:HWND,pid:Arc<AtomicU32>) {
        let handle=hwnd.0 as usize;
        let (tx,rx)=mpsc::channel();
        self.rx=Some(rx);
        self.result=None;
        std::thread::spawn(move || {
            if tx.send(measure(pid)).is_ok() {
                unsafe { let _=PostMessageW(Some(HWND(handle as _)),MEASURED,WPARAM(0),LPARAM(0)); }
            }
        });
    }

    pub fn pending(&self) -> bool { self.rx.is_some() }

    pub fn finish(&mut self) -> bool {
        let Some(rx)=&self.rx else { return false };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty)=>return false,
            Ok(result)=>self.result=result,
            Err(_)=>self.result=None,
        }
        self.rx=None;
        true
    }
}
