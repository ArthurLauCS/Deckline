
//! 本机单窗口订阅。首个实例一直持有同一个内核对象，断线后重复使用。
use std::{hash::{Hash,Hasher,DefaultHasher},sync::{Arc,mpsc},thread};
use windows::{core::{HSTRING,PCWSTR},Win32::{Foundation::*,Security::*,Storage::FileSystem::*,System::{IO::*,Pipes::*,Threading::*}}};
use crate::wire::{Wire,MAX_FRAME};

// 跟随重解析点后再判断卷和目录。只接受固定本地盘上的正式程序名。
fn trusted_image(path:&std::path::Path,expected:&str)->bool {
    use std::path::{Component,Prefix};
    let Ok(file)=path.canonicalize() else { return false };
    if !file.file_name().is_some_and(|n|n.eq_ignore_ascii_case(expected)) { return false }
    let Some(Component::Prefix(volume))=file.components().next() else { return false };
    let (Prefix::Disk(letter)|Prefix::VerbatimDisk(letter))=volume.kind() else { return false };
    let root=HSTRING::from(format!("{}:\\",letter as char));
    if unsafe { GetDriveTypeW(&root) }!=3 { return false }
    if file.components().any(|c|["temp","tmp","downloads","$recycle.bin","inetcache"].iter().any(|n|c.as_os_str().eq_ignore_ascii_case(n))) { return false }
    let name=crate::projects::key(&file);
    !std::env::temp_dir().canonicalize().is_ok_and(|dir|name.starts_with(&(crate::projects::key(&dir)+"\\")))
}

struct Handle(HANDLE);
impl Drop for Handle { fn drop(&mut self) { unsafe { let _=CloseHandle(self.0); } } }
use std::sync::atomic::{AtomicU64,Ordering::Relaxed};
const HEARTBEAT_TIMEOUT:u32=35000;
pub struct Pipe(Handle,AtomicU64);
// 句柄由 Arc 持有。每个读写方向都有自己独立的 OVERLAPPED 和事件。
unsafe impl Sync for Pipe {}
unsafe impl Send for Pipe {}

fn token(process:HANDLE)->windows::core::Result<Handle> {
    let mut t=HANDLE::default();
    unsafe { OpenProcessToken(process,TOKEN_QUERY,&mut t)?; }
    Ok(Handle(t))
}
fn info(t:&Handle,kind:TOKEN_INFORMATION_CLASS,buf:&mut [u64;128])->windows::core::Result<()> {
    let mut size=0;
    unsafe { GetTokenInformation(t.0,kind,Some(buf.as_mut_ptr().cast()),size_of_val(buf) as u32,&mut size) }
}
pub fn name()->windows::core::Result<String> {
    let mut hash=DefaultHasher::new();
    let t=token(unsafe { GetCurrentProcess() })?;
    let mut buf=[0;128];
    info(&t,TokenLogonSid,&mut buf)?;
    unsafe {
        let sid=(*buf.as_ptr().cast::<TOKEN_GROUPS>()).Groups[0].Sid;
        std::slice::from_raw_parts(sid.0.cast::<u8>(),GetLengthSid(sid) as usize).hash(&mut hash);
    }
    std::env::var_os("LOCALAPPDATA").hash(&mut hash);
    std::env::var_os("DECKLINE_HOST_PIPE").hash(&mut hash);
    Ok(format!(r"\\.\pipe\Deckline.Host.{:016x}",hash.finish()))
}

// 只授予数据读写和同步。GENERIC_WRITE 包含 FILE_CREATE_PIPE_INSTANCE。
const RIGHTS:u32=FILE_READ_DATA.0|FILE_WRITE_DATA.0|FILE_READ_ATTRIBUTES.0|SYNCHRONIZE.0;
impl Pipe {
    pub fn listen()->windows::core::Result<Arc<Self>> {
        unsafe {
            let t=token(GetCurrentProcess())?;
            let mut buf=[0;128];
            info(&t,TokenLogonSid,&mut buf)?;
            let sid=(*buf.as_ptr().cast::<TOKEN_GROUPS>()).Groups[0].Sid;
            let mut bytes=[0u64;64];
            let acl=bytes.as_mut_ptr().cast();
            InitializeAcl(acl,size_of_val(&bytes) as u32,ACL_REVISION)?;
            AddAccessAllowedAce(acl,ACL_REVISION,RIGHTS,sid)?;
            let mut sd=SECURITY_DESCRIPTOR::default();
            let ptr=PSECURITY_DESCRIPTOR((&raw mut sd).cast());
            InitializeSecurityDescriptor(ptr,1)?;
            SetSecurityDescriptorDacl(ptr,true,Some(acl),false)?;
            let attrs=SECURITY_ATTRIBUTES {nLength:size_of::<SECURITY_ATTRIBUTES>() as u32,lpSecurityDescriptor:ptr.0,..Default::default()};
            let mode=PIPE_TYPE_BYTE|PIPE_READMODE_BYTE|PIPE_WAIT|PIPE_REJECT_REMOTE_CLIENTS;
            let h=CreateNamedPipeW(&HSTRING::from(name()?),PIPE_ACCESS_DUPLEX|FILE_FLAG_OVERLAPPED|FILE_FLAG_FIRST_PIPE_INSTANCE,mode,1,65536,65536,0,Some(&attrs));
            if h.is_invalid() { return Err(windows::core::Error::from_thread()) }
            Ok(Arc::new(Self(Handle(h),AtomicU64::new(0))))
        }
    }
    pub fn open()->windows::core::Result<Arc<Self>> {
        let h=unsafe { CreateFileW(&HSTRING::from(name()?),RIGHTS,FILE_SHARE_NONE,None,OPEN_EXISTING,FILE_FLAG_OVERLAPPED|SECURITY_SQOS_PRESENT|SECURITY_IDENTIFICATION,None)? };
        Ok(Arc::new(Self(Handle(h),AtomicU64::new(0))))
    }
    pub fn peer(&self,server:bool)->Option<u32> {
        unsafe {
            let mut pid=0;

            if server { GetNamedPipeClientProcessId(self.0.0,&mut pid) } else { GetNamedPipeServerProcessId(self.0.0,&mut pid) }.ok()?;

            let process=Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,false,pid).ok()?);
            let me=token(GetCurrentProcess()).ok()?;
            let peer=token(process.0).ok()?;
            for kind in [TokenUser,TokenLogonSid] {
                let (mut a,mut b)=([0;128],[0;128]);
                info(&me,kind,&mut a).ok()?;
                info(&peer,kind,&mut b).ok()?;
                let sid=|p:*const u64|if kind==TokenUser { (*p.cast::<TOKEN_USER>()).User.Sid } else { (*p.cast::<TOKEN_GROUPS>()).Groups[0].Sid };
                EqualSid(sid(a.as_ptr()),sid(b.as_ptr())).ok()?;
            }
            let mut path=[0u16;32768];
            let mut size=path.len() as u32;
            QueryFullProcessImageNameW(process.0,PROCESS_NAME_WIN32,windows::core::PWSTR(path.as_mut_ptr()),&mut size).ok()?;

            let expected=if server { "deckline-workbench.exe" } else { "deckline-host.exe" };
            let path=String::from_utf16(&path[..size as usize]).ok()?;
            trusted_image(std::path::Path::new(&path),expected).then_some(pid)
        }
    }
    fn io(&self,timeout:u32,op:impl FnOnce(HANDLE,*mut OVERLAPPED)->windows::core::Result<()>)->Option<usize> {
        unsafe {
            let event=Handle(CreateEventW(None,true,false,PCWSTR::null()).ok()?);
            let mut ov=OVERLAPPED { hEvent:event.0,..Default::default() };
            let h=self.0.0;
            if let Err(e)=op(h,&raw mut ov) {
                if e.code()==ERROR_PIPE_CONNECTED.to_hresult() && timeout==INFINITE { return Some(0) }
                if e.code()!=ERROR_IO_PENDING.to_hresult() { return None }
            }
            // 反向的大帧仍在传输时，对端要读完才能处理心跳。小包和心跳自身不续期。
            let ready=loop {
                let progress=self.1.load(Relaxed);
                let before=std::time::Instant::now();
                let result=WaitForSingleObject(event.0,timeout);
                if result==WAIT_OBJECT_0 { break true }
                if result!=WAIT_TIMEOUT || timeout==INFINITE { break false }
                if timeout==HEARTBEAT_TIMEOUT && self.1.load(Relaxed)!=progress { continue }
                // 恢复运行时即使墙钟已跨过截止点，仍给另一端一次完整的响应机会。
                if before.elapsed().as_millis()<=timeout as u128+2000 { break false }
            };
            if !ready { let _=CancelIoEx(h,Some(&raw const ov)); }
            let mut n=0;
            GetOverlappedResult(h,&raw const ov,&mut n,true).ok()?;
            ready.then_some(n as usize)
        }
    }
    pub fn accept(&self)->bool { self.io(INFINITE,|h,p|unsafe { ConnectNamedPipe(h,Some(p)) }).is_some() }
    pub fn disconnect(&self) { unsafe { let _=DisconnectNamedPipe(self.0.0); } }
    fn read_exact(&self,mut buf:&mut [u8],timeout:u32)->Option<()> {
        while !buf.is_empty() {
            let n=self.io(timeout,|h,p|unsafe { ReadFile(h,Some(buf),None,Some(p)) })?;
            if n==0 { return None }
            buf=&mut buf[n..];
        }
        Some(())
    }
    pub fn receive<T:Wire>(&self)->Option<T> {
        // 首字节之后按传输进度计时，避免大帧占用下一次心跳的额度。
        self.read(HEARTBEAT_TIMEOUT)
    }
    pub fn read<T:Wire>(&self,timeout:u32)->Option<T> {
        let mut header=[0;4];
        self.read_exact(&mut header,timeout)?;
        let n=u32::from_le_bytes(header) as usize;
        if n==0 || n>MAX_FRAME { return None }
        let mut buf=vec![0;n];
        self.read_exact(&mut buf,30000)?;
        T::decode(&buf)
    }
    pub fn write(&self,bytes:&[u8])->Option<()> {
        if bytes.is_empty() || bytes.len()>MAX_FRAME { return None }
        for mut buf in [&(bytes.len() as u32).to_le_bytes()[..],bytes] {
            while !buf.is_empty() {
                let n=self.io(30000,|h,p|unsafe { WriteFile(h,Some(&buf[..buf.len().min(65536)]),None,Some(p)) })?;
                if n==0 { return None }
                if bytes.len()>=65536 { self.1.fetch_add(n as u64,Relaxed); }
                buf=&buf[n..];
            }
        }
        Some(())
    }
    pub fn writer(self:&Arc<Self>)->(mpsc::SyncSender<Arc<Vec<u8>>>,thread::JoinHandle<()>) {
        // 大帧仍与本轮日志共享，限制待发帧数，让慢读端的压力传回模型泵。
        let (tx,rx)=mpsc::sync_channel::<Arc<Vec<u8>>>(64);
        let pipe=self.clone();
        (tx,thread::spawn(move ||{
            for bytes in rx { if pipe.write(&bytes).is_none() { break } }
        }))
    }
}
