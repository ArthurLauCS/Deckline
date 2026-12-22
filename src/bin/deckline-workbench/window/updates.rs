//! 三家 CLI 的静默更新。后台查官方发布版本，有新版就在没人用它的时候直接装好，不打扰，也不显示版本。
use super::*;
use crate::{json::Json,language::tr};
use std::{path::Path,process::{Command,Stdio},sync::atomic::{AtomicU8,Ordering::*},time::Duration};

/// 主窗口收到后放开闲着的 Codex 连接，好让更新替换正在用的程序。
pub(super) const RELEASE:u32=WM_APP+193;
/// 更新结束，等着发送的会话可以继续。
pub(super) const DONE:u32=WM_APP+194;
const NAMES:[&str;3]=["Claude","Codex","Gemini"];
/// 正在替换文件的客户端，按 `NAMES` 的顺序各占一位。
static REPLACING:AtomicU8=AtomicU8::new(0);

/// 这家正在替换文件时先别启动它，几秒后就好。
pub(super) fn replacing(agent:&str)->Option<&'static str> {
    let i=NAMES.iter().position(|n|*n==agent)?;
    (REPLACING.load(Acquire)&1<<i!=0).then(||tr("正在更新到最新版，几秒后自动发送","Updating. Sends in a few seconds."))
}

fn version(text:&str)->Option<[u32;3]> {
    let mut parts=text.trim().trim_start_matches('v').split('.');
    let mut n=[0;3];
    for part in &mut n { *part=parts.next()?.parse().ok()?; }
    parts.next().is_none().then_some(n)
}

fn latest(name:&str)->Option<[u32;3]> {
    let (host,path)=match name {
        "Claude"=>("registry.npmjs.org","/@anthropic-ai/claude-code/latest"),
        "Codex"=>("registry.npmjs.org","/@openai/codex/latest"),
        _=>("antigravity.google","/api/releases.json"),
    };
    let (200,body)=crate::quota::http("GET",host,path,"Accept: application/json\r\n",None,None).ok()? else { return None };
    let j=Json::parse(&body)?;
    version(if name=="Gemini" { j.get("latest").get("cli") } else { &j }.get("version").str()?)
}

pub(super) fn start(frame:HWND) {
    if cfg!(test) || std::env::var_os("DECKLINE_TEST_SEQ").is_some() { return }
    let frame=frame.0 as usize;
    let _=thread_named("cli-updates",move ||{
        let frame=HWND(frame as _);
        std::thread::sleep(Duration::from_secs(20));
        loop {
            // 有一家因为正在用而没装上时，十分钟后再试；都是最新就六小时查一次。
            let waiting=NAMES.iter().enumerate().filter(|(i,name)|!refresh(frame,*i,name)).count();
            std::thread::sleep(Duration::from_secs(if waiting>0 { 600 } else { 6*3600 }));
            if !unsafe { IsWindow(Some(frame)) }.as_bool() { return }
        }
    });
}

fn thread_named(name:&str,run:impl FnOnce()+Send+'static)->bool { std::thread::Builder::new().name(name.into()).spawn(run).is_ok() }

/// 查一家并在需要时更新。返回 false 表示有新版但现在装不了，稍后再来。
fn refresh(frame:HWND,i:usize,name:&str)->bool {
    let Some(exe)=commands::native::client(name) else { return true };
    let (Some(old),Some(new))=(commands::native::installed(name).and_then(|v|version(&v)),latest(name)) else { return true };
    if new<=old { return true }
    // 正在运行的程序换不掉，硬装可能只装上一半。先请工作台放开自己闲着的连接，再看有没有别处在用。
    // agy 自带替换运行中程序的办法，不用等。
    if name!="Gemini" && in_use(&exe) {
        unsafe { let _=PostMessageW(Some(frame),RELEASE,WPARAM(i),LPARAM(0)); }
        std::thread::sleep(Duration::from_secs(6));
        if in_use(&exe) { return false }
    }
    REPLACING.fetch_or(1<<i,AcqRel);
    let begin=Instant::now();
    let done=run(&mut updater(name,&exe),Duration::from_secs(300));
    REPLACING.fetch_and(!(1<<i),AcqRel);
    unsafe { let _=PostMessageW(Some(frame),DONE,WPARAM(0),LPARAM(0)); }
    let show=|v:[u32;3]|format!("{}.{}.{}",v[0],v[1],v[2]);
    let now=commands::native::installed(name).and_then(|v|version(&v));
    crate::fault::note(&format!("更新 {name} {} → {} · {} · {} 秒",show(old),show(new),if now.is_some_and(|v|v>=new) { "已完成".to_owned() } else { format!("没有成功（{done}）") },begin.elapsed().as_secs()));
    now.is_some_and(|v|v>=new)
}

/// 用这家自己的方式更新，装在哪里就更新哪里。
fn updater(name:&str,exe:&Path)->Command {
    // npm 装的 Codex 由 npm 换：它自己的 update 会先占住正要被替换的程序。
    let prefix=exe.ancestors().find(|p|p.file_name().is_some_and(|n|n=="node_modules") && p.join("@openai/codex/package.json").is_file()).and_then(Path::parent);
    if name=="Codex" && let Some(prefix)=prefix {
        let mut cmd=Command::new("npm.cmd");
        cmd.args(["install","--global","--no-fund","--no-audit","--prefix"]).arg(prefix).arg("@openai/codex@latest");
        return cmd
    }
    let mut cmd=Command::new(exe);
    cmd.arg("update");
    cmd
}

fn run(cmd:&mut Command,limit:Duration)->String {
    for key in ["CLAUDECODE","CLAUDE_CODE_ENTRYPOINT","CODEX_THREAD_ID"] { cmd.env_remove(key); }
    cmd.current_dir(std::env::temp_dir()).stdin(Stdio::null()).stdout(Stdio::null());
    let (mut child,job)=match crate::process::spawn_job(cmd) { Ok(v)=>v,Err(e)=>return e.to_string() };
    drop(child.stderr.take());
    let begin=Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status))=>return status.code().map_or_else(||"中断".into(),|c|format!("退出码 {c}")),
            Ok(None) if begin.elapsed()<limit=>std::thread::sleep(Duration::from_millis(200)),
            _=>{ drop(job); let _=child.wait(); return "超时".into() }
        }
    }
}

/// 有没有进程正从这个程序所在的安装目录运行。
fn in_use(exe:&Path)->bool {
    use windows::Win32::System::{Diagnostics::ToolHelp::*,Threading::*};
    let root=exe.parent().unwrap_or(exe).to_string_lossy().to_lowercase();
    unsafe {
        let Ok(list)=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0) else { return true };
        let mut e=PROCESSENTRY32W { dwSize:size_of::<PROCESSENTRY32W>() as u32,..Default::default() };
        let mut found=false;
        let mut more=Process32FirstW(list,&mut e).is_ok();
        while more && !found {
            if let Ok(process)=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,false,e.th32ProcessID) {
                let (mut name,mut len)=([0u16;1024],1024);
                if QueryFullProcessImageNameW(process,PROCESS_NAME_WIN32,windows::core::PWSTR(name.as_mut_ptr()),&mut len).is_ok() {
                    found=String::from_utf16_lossy(&name[..len as usize]).to_lowercase().starts_with(&root);
                }
                let _=CloseHandle(process);
            }
            more=Process32NextW(list,&mut e).is_ok();
        }
        let _=CloseHandle(list);
        found
    }
}

#[test]
#[ignore="查询实际安装的三家 CLI 和公开版本，不安装更新"]
fn live_versions() {
    for name in NAMES {
        let local=commands::native::installed(name).unwrap();
        let exe=commands::native::client(name).unwrap();
        println!("{name} {local} {:?} · 占用 {} · {:?}",latest(name),in_use(&exe),updater(name,&exe));
        assert!(version(&local).is_some() && latest(name).is_some());
    }
}

#[test]
fn versions_compare_by_number_and_running_programs_are_never_replaced() {
    assert!(version("v1.10.0").unwrap()>version("1.9.9").unwrap());
    assert_eq!(version("1.2.3-beta"),None);
    assert!(in_use(&std::env::current_exe().unwrap()));
    assert!(!in_use(&std::env::temp_dir().join("deckline-没有这个目录/tool.exe")));
    assert_eq!(replacing("Codex"),None);
    REPLACING.fetch_or(2,AcqRel);
    assert!(replacing("Codex").is_some() && replacing("Claude").is_none());
    REPLACING.fetch_and(!2,AcqRel);
}
