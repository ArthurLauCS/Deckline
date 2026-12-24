//! 本机消息管道。问一句答一句，不等待审批和模型生成。
use std::time::{Duration,Instant};
use windows::{core::HSTRING,Win32::{Foundation::*,Security::*,Storage::FileSystem::*,System::{Pipes::*,Threading::*}}};

const PREFIX:&str=r"\\.\pipe\deckline-workbench-";
const LIMIT:usize=64*1024;

fn create(name:&str)->windows::core::Result<HANDLE> {
    unsafe {
        let mut token=HANDLE::default();
        OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&mut token)?;
        let mut user=[0u64;64];
        let mut size=0;
        let result=GetTokenInformation(token,TokenUser,Some(user.as_mut_ptr().cast()),size_of_val(&user) as u32,&mut size);
        let _=CloseHandle(token);
        result?;
        let sid=(*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let mut buffer=[0u64;64];
        let acl=buffer.as_mut_ptr().cast::<ACL>();
        InitializeAcl(acl,size_of_val(&buffer) as u32,ACL_REVISION)?;
        AddAccessAllowedAce(acl,ACL_REVISION,GENERIC_READ.0|GENERIC_WRITE.0,sid)?;
        let mut sd=SECURITY_DESCRIPTOR::default();
        let ptr=PSECURITY_DESCRIPTOR((&raw mut sd).cast());
        InitializeSecurityDescriptor(ptr,1)?;
        SetSecurityDescriptorDacl(ptr,true,Some(acl),false)?;
        let attrs=SECURITY_ATTRIBUTES {nLength:size_of::<SECURITY_ATTRIBUTES>() as u32,lpSecurityDescriptor:ptr.0,..Default::default()};
        let mode=PIPE_TYPE_MESSAGE|PIPE_READMODE_MESSAGE|PIPE_WAIT|PIPE_REJECT_REMOTE_CLIENTS;
        let pipe=CreateNamedPipeW(&HSTRING::from(name),PIPE_ACCESS_DUPLEX|FILE_FLAG_FIRST_PIPE_INSTANCE,mode,1,LIMIT as u32,LIMIT as u32,0,Some(&attrs));
        if pipe.is_invalid() { return Err(windows::core::Error::from_thread()) }
        Ok(pipe)
    }
}

/// 建一条管道，每条消息交给 `answer` 回答。返回管道名。
pub(crate) fn listen(id:String,answer:fn(&str)->Vec<u8>)->Option<String> {
    let name=format!("{PREFIX}{id}");
    let handle=create(&name).ok()?;
    let raw=handle.0 as usize;
    let worker=std::thread::Builder::new().name("dispatch".into()).spawn(move ||unsafe {
        let pipe=HANDLE(raw as _);
        let mut buf=vec![0;LIMIT];
        loop {
            if let Err(e)=ConnectNamedPipe(pipe,None) && e.code()!=ERROR_PIPE_CONNECTED.to_hresult() { break }
            let deadline=Instant::now()+Duration::from_secs(3);
            let mut replied=false;
            while Instant::now()<deadline {
                let mut available=0;
                if PeekNamedPipe(pipe,None,0,None,Some(&mut available),None).is_err() { break }
                if !replied && available>0 {
                    let mut n=0;
                    if ReadFile(pipe,Some(&mut buf),Some(&mut n),None).is_err() { break }
                    let reply=std::str::from_utf8(&buf[..n as usize]).map_or_else(|_|vec![0],answer);
                    if WriteFile(pipe,Some(&reply),None,None).is_err() { break }
                    replied=true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let _=DisconnectNamedPipe(pipe);
        }
        let _=CloseHandle(pipe);
    });
    if worker.is_err() { unsafe { let _=CloseHandle(handle); } return None }
    Some(name)
}

fn ask(name:&str,raw:&str)->Option<Vec<u8>> {
    if raw.len()>LIMIT || !name.starts_with(PREFIX) { return None }
    let mut reply=vec![0;LIMIT];
    let mut n=0;
    let sent=unsafe { CallNamedPipeW(&HSTRING::from(name),Some(raw.as_ptr().cast()),raw.len() as u32,Some(reply.as_mut_ptr().cast()),LIMIT as u32,&mut n,3000) };
    reply.truncate(n as usize);
    sent.as_bool().then_some(reply)
}

/// 只要对方受理没有。
pub(crate) fn send(name:&str,raw:&str)->bool { ask(name,raw)==Some(vec![1]) }

/// 要对方的回话。
pub(crate) fn call(name:&str,raw:&str)->Option<String> { ask(name,raw).and_then(|b|String::from_utf8(b).ok()).filter(|s|!s.is_empty())
}
