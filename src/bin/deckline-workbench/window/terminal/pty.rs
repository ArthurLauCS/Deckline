//! Windows 伪终端。进程放进作业对象，关掉时连同它开出的子进程一起结束，不留后台残留。
use std::{collections::BTreeMap,ffi::{OsStr,OsString},fs::File,io::{self,Write},os::windows::{ffi::OsStrExt,io::{AsRawHandle,FromRawHandle,OwnedHandle}},path::Path,process::Command};
use windows::{core::{PCWSTR,PWSTR},Win32::{Foundation::*,System::{Console::*,JobObjects::*,Pipes::CreatePipe,Threading::*}}};

pub(super) struct Pty {
    console:HPCON,
    write:File,
    process:OwnedHandle,
    job:OwnedHandle,
}
unsafe impl Send for Pty {}

fn owned(h:HANDLE)->OwnedHandle { unsafe { OwnedHandle::from_raw_handle(h.0) } }

impl Pty {
    /// 打开终端并启动程序，返回终端和它的输出。
    pub(super) fn open(cmd:&Command,dir:&Path,(cols,rows):(u16,u16))->io::Result<(Self,File)> {
        unsafe {
            let pipe=||->io::Result<(OwnedHandle,OwnedHandle)> {
                let (mut read,mut write)=(HANDLE::default(),HANDLE::default());
                CreatePipe(&mut read,&mut write,None,0)?;
                Ok((owned(read),owned(write)))
            };
            let (input,write)=pipe()?;
            let (read,output)=pipe()?;
            let console=CreatePseudoConsole(COORD { X:cols as i16,Y:rows as i16 },HANDLE(input.as_raw_handle()),HANDLE(output.as_raw_handle()),0)?;
            match start(cmd,dir,console) {
                Ok((process,job))=>Ok((Self { console,write:write.into(),process,job },read.into())),
                Err(e)=>{ ClosePseudoConsole(console); Err(e) }
            }
        }
    }

    pub(super) fn write(&mut self,data:&[u8])->io::Result<()> { self.write.write_all(data) }

    pub(super) fn resize(&self,(cols,rows):(u16,u16)) {
        unsafe { let _=ResizePseudoConsole(self.console,COORD { X:cols as i16,Y:rows as i16 }); }
    }

    /// 终端里还活着的所有进程，包括程序自己开出来的。
    pub(super) fn processes(&self)->Vec<u32> {
        #[repr(C)]
        struct List { head:JOBOBJECT_BASIC_PROCESS_ID_LIST,_more:[usize;255] }
        unsafe {
            let mut list:List=std::mem::zeroed();
            // 超过这么多时只拿到前面的，够用。
            let _=QueryInformationJobObject(Some(HANDLE(self.job.as_raw_handle())),JobObjectBasicProcessIdList,(&raw mut list).cast(),size_of::<List>() as u32,None);
            let ids=(&raw const list.head.ProcessIdList).cast::<usize>();
            (0..(list.head.NumberOfProcessIdsInList as usize).min(256)).map(|i|*ids.add(i) as u32).collect()
        }
    }

    /// 程序已经退出时返回退出码。
    pub(super) fn exited(&self)->Option<u32> {
        let h=HANDLE(self.process.as_raw_handle());
        let mut code=0;
        unsafe { (WaitForSingleObject(h,0)==WAIT_OBJECT_0 && GetExitCodeProcess(h,&mut code).is_ok()).then_some(code) }
    }
}

impl Drop for Pty { fn drop(&mut self) { unsafe { ClosePseudoConsole(self.console); } } }

unsafe fn start(cmd:&Command,dir:&Path,console:HPCON)->io::Result<(OwnedHandle,OwnedHandle)> {
    unsafe {
        let job=owned(CreateJobObjectW(None,None)?);
        let mut limits=JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags=JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(HANDLE(job.as_raw_handle()),JobObjectExtendedLimitInformation,(&raw const limits).cast(),size_of_val(&limits) as u32)?;
        let mut bytes=0;
        let _=InitializeProcThreadAttributeList(None,1,None,&mut bytes);
        let mut space=vec![0usize;bytes.div_ceil(size_of::<usize>())];
        let list=LPPROC_THREAD_ATTRIBUTE_LIST(space.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(list),1,None,&mut bytes)?;
        let result=(||->io::Result<_> {
            UpdateProcThreadAttribute(list,0,PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,Some(console.0 as _),size_of::<HPCON>(),None,None)?;
            let mut info=STARTUPINFOEXW::default();
            info.StartupInfo.cb=size_of::<STARTUPINFOEXW>() as u32;
            // 不继承本进程的标准流，程序的输入输出只走伪终端。
            info.StartupInfo.dwFlags=STARTF_USESTDHANDLES;
            info.lpAttributeList=list;
            let mut line=command_line(cmd);
            let env=environment(cmd);
            let dir=wide(dir.as_os_str());
            let mut made=PROCESS_INFORMATION::default();
            CreateProcessW(None,Some(PWSTR(line.as_mut_ptr())),None,None,false,EXTENDED_STARTUPINFO_PRESENT|CREATE_UNICODE_ENVIRONMENT|CREATE_SUSPENDED,
                Some(env.as_ptr().cast()),PCWSTR(dir.as_ptr()),&info.StartupInfo,&mut made)?;
            let (process,thread)=(owned(made.hProcess),owned(made.hThread));
            if let Err(e)=AssignProcessToJobObject(HANDLE(job.as_raw_handle()),made.hProcess) { let _=TerminateProcess(made.hProcess,1); return Err(e.into()) }
            ResumeThread(HANDLE(thread.as_raw_handle()));
            Ok(process)
        })();
        DeleteProcThreadAttributeList(list);
        Ok((result?,job))
    }
}

fn wide(s:&OsStr)->Vec<u16> { s.encode_wide().chain([0]).collect() }

/// 按 Windows 程序共同遵守的规则加引号，参数里的空格、引号和结尾反斜杠都原样送达。
fn command_line(cmd:&Command)->Vec<u16> {
    let mut out=Vec::new();
    for arg in std::iter::once(cmd.get_program()).chain(cmd.get_args()) {
        if !out.is_empty() { out.push(b' ' as u16); }
        let text=arg.encode_wide().collect::<Vec<_>>();
        if !text.is_empty() && !text.iter().any(|&c|matches!(c,0x20|0x09|0x0a|0x22)) { out.extend(text); continue }
        out.push(0x22);
        let mut slashes=0;
        for c in text {
            if c==0x22 { out.extend(std::iter::repeat_n(0x5c,slashes+1)); }
            slashes=if c==0x5c { slashes+1 } else { 0 };
            out.push(c);
        }
        out.extend(std::iter::repeat_n(0x5c,slashes));
        out.push(0x22);
    }
    out.push(0);
    out
}

/// 继承当前环境，再套用这条命令自己的增删。变量名不分大小写。
fn environment(cmd:&Command)->Vec<u16> {
    let upper=|k:&OsStr|k.to_string_lossy().to_uppercase();
    let mut all=std::env::vars_os().map(|(k,v)|(upper(&k),(k,v))).collect::<BTreeMap<String,(OsString,OsString)>>();
    for (k,v) in cmd.get_envs() {
        match v { Some(v)=>{ all.insert(upper(k),(k.into(),v.into())); } None=>{ all.remove(&upper(k)); } }
    }
    let mut out=Vec::new();
    for (k,v) in all.into_values() { out.extend(k.encode_wide().chain([b'=' as u16]).chain(v.encode_wide()).chain([0])); }
    out.push(0);
    out
}

#[test]
fn arguments_reach_the_program_unchanged() {
    use windows::Win32::UI::Shell::CommandLineToArgvW;
    let args=["plain","two words","quote\"inside",r"C:\path with space\",r#"{"a":"b \" c"}"#,"","中文 参数","换行\n结尾"];
    let mut cmd=Command::new(r"C:\Program Files\tool.exe");
    cmd.args(args);
    let line=command_line(&cmd);
    unsafe {
        let mut n=0;
        let list=CommandLineToArgvW(PCWSTR(line.as_ptr()),&mut n);
        let read=std::slice::from_raw_parts(list,n as usize).iter().skip(1).map(|p|p.to_string().unwrap()).collect::<Vec<_>>();
        assert_eq!(read,args);
        LocalFree(Some(HLOCAL(list.cast())));
    }
}

#[test]
fn program_runs_inside_the_terminal_and_gets_only_the_requested_environment() {
    use std::io::Read;
    let mut cmd=Command::new(std::env::var_os("ComSpec").unwrap());
    cmd.args(["/d","/c","ping -n 2 127.0.0.1>nul& echo [%DECKLINE_PTY%][%USERPROFILE%]& exit 7"]).env("DECKLINE_PTY","终端ok").env_remove("userprofile");
    let (pty,mut read)=Pty::open(&cmd,&std::env::temp_dir(),(80,24)).unwrap();
    let reader=std::thread::spawn(move ||{ let mut all=Vec::new(); let _=read.read_to_end(&mut all); all });
    let end=std::time::Instant::now()+std::time::Duration::from_secs(10);
    assert!((1..=2).contains(&pty.processes().len()));
    while pty.exited().is_none() { assert!(std::time::Instant::now()<end); std::thread::sleep(std::time::Duration::from_millis(20)); }
    assert_eq!((pty.exited(),pty.processes().len()),(Some(7),0));
    drop(pty);
    let text=String::from_utf8_lossy(&reader.join().unwrap()).into_owned();
    assert!(text.contains("[终端ok][%USERPROFILE%]"),"{text:?}");
}
