//! 只管理本次启动的命令行进程。挂入作业前保持主线程暂停，避免漏掉早期孙进程。
use std::{io::{self,BufRead,BufReader,Read,Write},os::windows::{io::{AsRawHandle,FromRawHandle,OwnedHandle},process::CommandExt,fs::MetadataExt},process::{Child,Command,Stdio},sync::{Arc,Mutex,mpsc},thread};
use windows::Win32::{Foundation::*,System::{JobObjects::*,Threading::*,Diagnostics::ToolHelp::*}};

struct Owned(HANDLE);
impl Drop for Owned { fn drop(&mut self) { unsafe { let _=CloseHandle(self.0); } } }

pub struct Job {
    handle:Option<OwnedHandle>,
    name:&'static str,
    tail:Arc<Mutex<Vec<u8>>>,
}

pub(crate) fn spawn_job(cmd:&mut Command)->io::Result<(Child,OwnedHandle)> {
    unsafe {
        let handle=Owned(CreateJobObjectW(None,None)?);
        let mut info=JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags=JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(handle.0,JobObjectExtendedLimitInformation,(&raw const info).cast(),size_of_val(&info) as u32)?;
        let mut child=cmd.creation_flags((CREATE_NO_WINDOW|CREATE_SUSPENDED).0).stderr(Stdio::piped()).spawn()?;
        let start=||->windows::core::Result<()> {
            AssignProcessToJobObject(handle.0,HANDLE(child.as_raw_handle()))?;
            let list=Owned(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD,0)?);
            let mut entry=THREADENTRY32 { dwSize:size_of::<THREADENTRY32>() as u32,..Default::default() };
            Thread32First(list.0,&mut entry)?;
            while entry.th32OwnerProcessID!=child.id() { Thread32Next(list.0,&mut entry)?; }
            let thread=Owned(OpenThread(THREAD_SUSPEND_RESUME,false,entry.th32ThreadID)?);
            if ResumeThread(thread.0)==u32::MAX { return Err(windows::core::Error::from_thread()) }
            Ok(())
        };
        if let Err(e)=start() { let _=child.kill(); let _=child.wait(); return Err(e.into()) }
        Ok((child,OwnedHandle::from_raw_handle(std::mem::ManuallyDrop::new(handle).0.0)))
    }
}

pub fn launch(cmd:&mut Command,name:&'static str)->io::Result<(Child,Job)> {
    let (mut child,handle)=spawn_job(cmd)?;
    let mut stderr=child.stderr.take().unwrap();
    let job=Job { handle:Some(handle),name,tail:Default::default() };
    let tail=job.tail.clone();
    thread::Builder::new().spawn(move ||{
        let mut buf=[0;4096];
        while let Ok(n)=stderr.read(&mut buf) {
            if n==0 { break }
            let mut last=tail.lock().unwrap();
            last.extend_from_slice(&buf[..n]);
            let excess=last.len().saturating_sub(16384);
            last.drain(..excess);
        }
    })?;
    Ok((child,job))
}

impl Job {
    pub fn finish(&mut self,failed:bool) {
        drop(self.handle.take());
        if !failed { return }
        // 错误输出可能含项目内容，每家只保留最后一次错误，使用当前用户密钥。
        let Some(base)=std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).filter(|p|p.is_absolute()) else { return };
        let dir=base.join("Deckline/Workbench");
        if let Ok(bytes)=crate::protected::protect(&self.tail.lock().unwrap(),true) {
            let _=std::fs::create_dir_all(&dir);
            let _=std::fs::write(dir.join(format!("{}.stderr.bin",self.name)),bytes);
        }
    }
}

// 允许 48 MiB 内嵌图片和协议字段。限额含换行，到达上限只查看缓冲区，避免扩容。
pub const RECORD_BYTES:usize=64*1024*1024;
pub fn read_record(input:&mut impl BufRead,raw:&mut Vec<u8>,limit:usize)->io::Result<usize> {
    raw.clear();
    let n=input.take(limit as u64).read_until(b'\n',raw)?;
    if n==limit && !raw.ends_with(b"\n") && !input.fill_buf()?.is_empty() { return Err(io::Error::new(io::ErrorKind::FileTooLarge,record_error(io::ErrorKind::FileTooLarge))) }
    Ok(n)
}
fn record_error(kind:io::ErrorKind)->&'static str {
    use crate::language::tr;
    if kind==io::ErrorKind::FileTooLarge { tr("单条记录超过 64 MiB，已停止读取，请核对结果","Record exceeds 64 MiB. Reading stopped. Check the result.") }
    else { tr("读取中断，请核对结果","Read interrupted. Check the result.") }
}

pub fn lines(stream:impl Read)->impl Iterator<Item=Result<String,&'static str>> {
    let mut input=BufReader::new(stream);
    let mut raw=Vec::new();
    let mut done=false;
    std::iter::from_fn(move ||{
        if done { return None }
        match read_record(&mut input,&mut raw,RECORD_BYTES) {
            Ok(0)=>None,
            Ok(_)=>Some(Ok(String::from_utf8_lossy(&raw).trim_end_matches(['\r','\n']).into())),
            Err(e)=>{ done=true; Some(Err(record_error(e.kind()))) }
        }
    })
}

#[test]
fn oversized_history_and_protocol_stop_at_the_record_boundary() {
    let huge=||io::repeat(b'x').take(RECORD_BYTES as u64+1).chain(&b"\n{}\n"[..]);
    let mut records=lines(huge());
    assert!(records.next().unwrap().unwrap_err().contains("64 MiB"));
    assert!(records.next().is_none());
    let error=crate::history::parse(BufReader::new(huge()),None).err().unwrap();
    assert_eq!(error.kind(),io::ErrorKind::FileTooLarge);
    assert!(error.to_string().contains("64 MiB"));
}

#[test]
fn bounded_record_stops_before_allocating_the_rest() {
    let mut raw=Vec::new();
    let mut input=&b"abc\nabcdef\nmore\n"[..];
    assert_eq!(read_record(&mut input,&mut raw,4).unwrap(),4);
    assert_eq!(read_record(&mut input,&mut raw,4).unwrap_err().kind(),io::ErrorKind::FileTooLarge);
    assert_eq!(raw,b"abcd");
    assert_eq!(input,b"ef\nmore\n");
}

// 不让管道反压阻塞停止、超时和关窗事件。
pub struct Input { tx:mpsc::SyncSender<Vec<u8>>, buffer:Vec<u8> }
impl Input {
    pub fn new(mut pipe:std::process::ChildStdin)->Self {
        let (tx,rx)=mpsc::sync_channel::<Vec<u8>>(64);
        thread::spawn(move ||while let Ok(bytes)=rx.recv() { if pipe.write_all(&bytes).is_err() { break } });
        Self { tx,buffer:Vec::new() }
    }
}
impl Write for Input {
    fn write(&mut self,b:&[u8])->io::Result<usize> {
        self.buffer.extend_from_slice(b);
        if b.last()==Some(&b'\n') { self.flush()?; }
        Ok(b.len())
    }
    fn flush(&mut self)->io::Result<()> {
        if self.buffer.is_empty() { return Ok(()) }
        self.tx.try_send(std::mem::take(&mut self.buffer)).map_err(|_|io::ErrorKind::BrokenPipe.into())
    }
}

pub fn cleanup() {
    if let Some(base)=std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).filter(|p|p.is_absolute()) {
        cleanup_at(&base);
    }
}

fn cleanup_at(base:&std::path::Path) {
    use std::{fs,os::windows::fs::OpenOptionsExt,path::Path};
    let plain=|dir:&Path|fs::symlink_metadata(dir).is_ok_and(|m|m.is_dir() && m.file_attributes()&0x400==0);
    let root=base.join("Deckline/Workbench");
    if !plain(&base.join("Deckline")) || !plain(&root) { return }
    for agent in ["Commands","Gemini"] {
        let parent=root.join(agent);
        if !plain(&parent) { continue }
        for e in fs::read_dir(parent).into_iter().flatten().flatten() {
            let dir=e.path();
            if !plain(&dir) || !crate::gemini::valid(&e.file_name().to_string_lossy()) { continue }
            // 清理也要持锁。旧版没有 active，原子创建并占用，其他打开失败一律跳过。
            let lock=dir.join("active");
            let Ok(lease)=fs::OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(&lock) else { continue };
            if agent=="Commands" {
                for f in ["git.exe","gh.exe","glab.exe"] { let _=fs::remove_file(dir.join(f)); }
            } else {
                let rules=dir.join(".agents");
                if plain(&rules) {
                    for f in ["hooks.json","ready"] { let _=fs::remove_file(rules.join(f)); }
                    let _=fs::remove_dir(rules);
                }
            }
            drop(lease);
            let _=fs::remove_file(lock);
            let _=fs::remove_dir(dir);
        }
    }
}

#[test]
fn job_closes_and_lines_survive_invalid_utf8() {
    let mut cmd=Command::new("cmd.exe");
    cmd.args(["/d","/c","set /p answer="]).stdin(Stdio::piped());
    let (mut child,mut job)=launch(&mut cmd,"test").unwrap();
    job.finish(false);
    assert!(child.wait().is_ok());
    assert_eq!(lines(&b"x\xff\r\nok\n"[..]).map(Result::unwrap).collect::<Vec<_>>(),["x�","ok"]);
}

#[test]
fn cleanup_respects_live_commands_and_collects_abandoned_directories() {
    use std::{fs,os::windows::fs::OpenOptionsExt};
    if let Some(dir)=std::env::var_os("DECKLINE_TEST_CLEANUP") {
        assert_eq!(Some(dir),std::env::var_os("LOCALAPPDATA"));
        cleanup();
        return
    }
    let root=crate::config::TempDir(crate::config::temp_path());
    let parent=root.0.join("Deckline/Workbench/Commands");
    let dirs=["00000000-0000-0000-0000-000000000001","00000000-0000-0000-0000-000000000002"].map(|id|parent.join(id));
    let names=["git.exe","gh.exe","glab.exe"];
    for dir in &dirs {
        fs::create_dir_all(dir).unwrap();
        for name in names { fs::write(dir.join(name),b"guard").unwrap(); }
    }
    let lease=fs::OpenOptions::new().write(true).create_new(true).share_mode(0).open(dirs[0].join("active")).unwrap();
    // 让另一个进程走启动时的真实清理入口，隔离到本测试的目录。
    let status=Command::new(std::env::current_exe().unwrap())
        .env("LOCALAPPDATA",&root.0).env("DECKLINE_TEST_CLEANUP",&root.0)
        .args(["--exact","process::cleanup_respects_live_commands_and_collects_abandoned_directories"]).output().unwrap();
    assert!(status.status.success());
    assert!(names.iter().all(|name|dirs[0].join(name).is_file()));
    assert!(!dirs[1].exists());
    drop(lease);
    cleanup_at(&root.0);
    assert!(!dirs[0].exists());
}
