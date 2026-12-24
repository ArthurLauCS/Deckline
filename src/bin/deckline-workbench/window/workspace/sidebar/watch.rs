//! 一个完成端口等待所有目录。根目录只订阅目录名，普通源码保存不会触发扫描。
use super::*;
use std::{cell::UnsafeCell,collections::BTreeSet,os::windows::io::{AsRawHandle,FromRawHandle,OwnedHandle},thread::JoinHandle,sync::Arc};
use windows::Win32::{Storage::FileSystem::*,System::{IO::*,Threading::{GetCurrentThread,SetThreadPriority,THREAD_MODE_BACKGROUND_BEGIN,INFINITE}}};

pub(super) const CHANGED:u32=WM_APP+43;
pub(super) const RESCAN:usize=31;
pub(super) const FOCUS:usize=32;

#[derive(Clone,Copy,Eq,Ord,PartialEq,PartialOrd)]
enum Kind { Root, Git, Trees, Parent }

pub(super) struct Targets(BTreeSet<(PathBuf,Kind)>);
impl Targets {
    pub fn new(roots:&[PathBuf],list:&[Project],base:Option<&Path>)->Self {
        let mut paths=BTreeSet::new();
        for root in roots { paths.insert((root.clone(),Kind::Root)); }
        for p in list {
            // 用户另外指定了放工作树的目录，也跟着看。
            if let Some(parent)=base.map(|b|b.join(projects::name(p.root()))) && p.trees.iter().any(|t|t.main) && parent.is_dir() { paths.insert((parent,Kind::Parent)); }
            for t in &p.trees {
                if !t.main && !t.general() && let Some(parent)=t.dir.parent() && !projects::under_roots(parent,roots) {
                    paths.insert((parent.to_owned(),Kind::Parent));
                }
            }
            let git=p.root().join(".git");
            if !git.is_dir() { continue }
            paths.insert((git.clone(),Kind::Git));
            let trees=git.join("worktrees");
            if trees.is_dir() { paths.insert((trees,Kind::Trees)); }
        }
        Self(paths)
    }
}

fn relevant(kind:Kind,data:&[u32])->bool {
    // FILE_NOTIFY_INFORMATION 的文件名按字节计长，缓冲溢出或记录不完整时重新核对。
    let mut offset=0;
    loop {
        let Some(&[next,_,len])=data.get(offset..offset+3) else { return true };
        let Some(words)=data.get(offset+3..offset+3+(len as usize).div_ceil(4)) else { return true };
        let wide=unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u16>(),len as usize/2) };
        let path=String::from_utf16_lossy(wide);
        let parts=path.split('\\').count();
        let leaf=path.rsplit('\\').next().unwrap_or("");
        let hit=match kind {
            Kind::Parent=>parts==1,
            Kind::Root=>parts<=2 || leaf.eq_ignore_ascii_case(".git") && parts<=3,
            Kind::Git=>leaf.eq_ignore_ascii_case("HEAD") || leaf.eq_ignore_ascii_case("worktrees"),
            Kind::Trees=>parts==1 || parts==2 && (leaf.eq_ignore_ascii_case("HEAD") || leaf.eq_ignore_ascii_case("gitdir")),
        };
        if hit || next==0 { return hit }
        if next<12 || next%4!=0 { return true }
        offset+=next as usize/4;
    }
}

struct Request { op:OVERLAPPED,buffer:[u32;2048] }
struct Directory {
    file:OwnedHandle,
    kind:Kind,
    // 内核写入期间地址必须固定，取到相应完成包后才可读取或释放。
    request:Box<UnsafeCell<Request>>,
}
impl Directory {
    fn open(port:HANDLE,index:usize,path:&Path,kind:Kind)->Result<Self> {
        unsafe {
            let h=CreateFileW(&windows::core::HSTRING::from(path),FILE_LIST_DIRECTORY.0,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,
                None,OPEN_EXISTING,FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OVERLAPPED,None)?;
            let file=OwnedHandle::from_raw_handle(h.0);
            CreateIoCompletionPort(h,Some(port),index,1)?;
            let request=Box::new(UnsafeCell::new(Request { op:OVERLAPPED::default(),buffer:[0;2048] }));
            let mut dir=Self { file,kind,request };
            dir.arm()?;
            Ok(dir)
        }
    }

    fn arm(&mut self)->Result<()> {
        let mut filter=FILE_NOTIFY_CHANGE_DIR_NAME;
        if matches!(self.kind,Kind::Git|Kind::Trees) { filter|=FILE_NOTIFY_CHANGE_FILE_NAME|FILE_NOTIFY_CHANGE_LAST_WRITE; }
        unsafe {
            let r=&mut *self.request.get();
            r.op=OVERLAPPED::default();
            ReadDirectoryChangesW(HANDLE(self.file.as_raw_handle()),r.buffer.as_mut_ptr().cast(),std::mem::size_of_val(&r.buffer) as u32,
                matches!(self.kind,Kind::Root|Kind::Trees),filter,None,Some(&mut r.op),None)?;
        }
        Ok(())
    }
}

// 一个目录只有一个在途请求，收到对应完成包后才可回收整个槽位。
fn complete(slot:&mut Option<Directory>,bytes:Option<u32>)->bool {
    let mut d=slot.take().unwrap();
    let Some(bytes)=bytes else { return true };
    let data=unsafe { &(*d.request.get()).buffer };
    let changed=relevant(d.kind,&data[..(bytes as usize).div_ceil(4).min(data.len())]);
    if d.arm().is_err() { return true }
    *slot=Some(d);
    changed
}

pub(super) struct Watch {
    targets:Targets,
    port:Arc<OwnedHandle>,
    worker:JoinHandle<()>,
}

impl Watch {
    #[cfg(test)]
    pub(super) fn watches_trees(&self,repo:&Path)->bool {
        self.targets.0.contains(&(repo.join(".git/worktrees"),Kind::Trees))
    }

    pub fn matches(&self,targets:&Targets)->bool {
        self.targets.0==targets.0 && !self.worker.is_finished()
    }

    pub fn start(targets:Targets,hwnd:HWND)->Option<Self> {
        if targets.0.is_empty() { return None }
        let port=Arc::new(unsafe { OwnedHandle::from_raw_handle(CreateIoCompletionPort(INVALID_HANDLE_VALUE,None,0,1).ok()?.0) });
        let handle=port.clone();
        let paths=targets.0.clone();
        let window=hwnd.0 as usize;
        let worker=std::thread::Builder::new().name("worktrees".into()).spawn(move||unsafe {
            let _=SetThreadPriority(GetCurrentThread(),THREAD_MODE_BACKGROUND_BEGIN);
            let port=HANDLE(handle.as_raw_handle());
            let mut dirs=Vec::with_capacity(paths.len());
            for (path,kind) in paths {
                if Arc::strong_count(&handle)==1 { break }
                if let Ok(dir)=Directory::open(port,dirs.len(),&path,kind) { dirs.push(Some(dir)); }
            }
            // 补上扫描开始到监听就绪之间的变化；目标集合未变时不会重复安装。
            if !dirs.is_empty() && Arc::strong_count(&handle)>1 { let _=PostMessageW(Some(HWND(window as _)),CHANGED,WPARAM(0),LPARAM(0)); }
            let mut stopping=false;
            while dirs.iter().any(Option::is_some) {
                let (mut bytes,mut index,mut op)=(0,0,std::ptr::null_mut());
                let result=GetQueuedCompletionStatus(port,&mut bytes,&mut index,&mut op,INFINITE);
                if op.is_null() {
                    stopping=true;
                    for d in dirs.iter().flatten() {
                        let _=CancelIoEx(HANDLE(d.file.as_raw_handle()),None);
                    }
                    continue
                }
                let rearm=!stopping && result.is_ok();
                if complete(&mut dirs[index],rearm.then_some(bytes)) && !stopping && Arc::strong_count(&handle)>1 {
                    let _=PostMessageW(Some(HWND(window as _)),CHANGED,WPARAM(0),LPARAM(0));
                }
            }
        }).ok()?;
        Some(Self { targets,port,worker })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // 打开网络目录或取消请求可能阻塞。端口和在途缓冲由后台线程持有，关窗无需等待。
        unsafe { let _=PostQueuedCompletionStatus(HANDLE(self.port.as_raw_handle()),0,0,None); }
    }
}

#[test]
fn late_worktrees_directory_changes_watch_targets() {
    let tmp=crate::config::TempDir(crate::config::temp_path());
    let repo=tmp.0.join("main");
    let git=repo.join(".git");
    std::fs::create_dir_all(&git).unwrap();
    let list=[Project { title:"repo".into(),prunable:0,trees:vec![Tree::folder(repo)] }];
    let before=Targets::new(&[],&list,None);
    assert!(before.0.contains(&(git.clone(),Kind::Git)));
    let trees=git.join("worktrees");
    assert!(!before.0.contains(&(trees.clone(),Kind::Trees)));
    std::fs::create_dir(&trees).unwrap();
    assert!(Targets::new(&[],&list,None).0.contains(&(trees,Kind::Trees)));
}

#[test]
fn general_slot_adds_no_watch_of_its_own() {
    let tmp=crate::config::TempDir(crate::config::temp_path());
    let repo=tmp.0.join("main");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let plain=[Project { title:"repo".into(),prunable:0,trees:vec![Tree::folder(repo.clone())] }];
    let with=[Project { title:"repo".into(),prunable:0,trees:vec![Tree::general_of(&repo),Tree::folder(repo)] }];
    // 外部根目录之外的项目：通用对话不把主仓库根目录当作工作树父目录额外监听。
    assert!(Targets::new(&[],&with,None).0==Targets::new(&[],&plain,None).0);
}

#[test]
fn failed_completion_releases_the_directory_before_other_watches_stop() {
    let tmp=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir(&tmp.0).unwrap();
    unsafe {
        let port=CreateIoCompletionPort(INVALID_HANDLE_VALUE,None,0,1).unwrap();
        let _owner=OwnedHandle::from_raw_handle(port.0);
        let mut slot=Some(Directory::open(port,0,&tmp.0,Kind::Trees).unwrap());
        let file=HANDLE(slot.as_ref().unwrap().file.as_raw_handle());
        CancelIoEx(file,None).unwrap();
        let (mut bytes,mut index,mut op)=(0,0,std::ptr::null_mut());
        assert!(GetQueuedCompletionStatus(port,&mut bytes,&mut index,&mut op,4000).is_err());
        assert!(!op.is_null());
        assert!(complete(&mut slot,None));
        assert!(slot.is_none());
        let exclusive=CreateFileW(&windows::core::HSTRING::from(tmp.0.as_path()),FILE_LIST_DIRECTORY.0,FILE_SHARE_MODE(0),
            None,OPEN_EXISTING,FILE_FLAG_BACKUP_SEMANTICS,None).unwrap();
        drop(OwnedHandle::from_raw_handle(exclusive.0));
    }
}

#[test]
fn closing_a_watch_does_not_wait_for_a_blocked_worker() {
    let port=unsafe { OwnedHandle::from_raw_handle(CreateIoCompletionPort(INVALID_HANDLE_VALUE,None,0,1).unwrap().0) };
    let (tx,rx)=std::sync::mpsc::channel::<()>();
    let worker=std::thread::spawn(move||{ let _=rx.recv_timeout(std::time::Duration::from_secs(3)); });
    let watch=Watch { targets:Targets(BTreeSet::new()),port:Arc::new(port),worker };
    let start=Instant::now();
    drop(watch);
    assert!(start.elapsed()<std::time::Duration::from_secs(1));
    drop(tx);
}

#[test]
fn native_notifications_cover_add_head_remove_and_shutdown() {
    use std::{fs,time::Duration};
    // 只创建普通临时文件，模拟 Windows 通知，不接触任何仓库。
    let dir=crate::config::TempDir(crate::config::temp_path());
    let meta=dir.0.join("metadata");
    let trees=meta.join("worktrees");
    fs::create_dir_all(&trees).unwrap();
    let (hwnd,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(hwnd);
    let wait=||{
        let start=Instant::now();
        let mut msg=MSG::default();
        while !unsafe { PeekMessageW(&mut msg,Some(hwnd),CHANGED,CHANGED,PM_REMOVE).as_bool() } {
            assert!(start.elapsed()<Duration::from_secs(4),"未收到目录变更");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    for (path,kind) in [(&dir.0,Kind::Root),(&meta,Kind::Git),(&trees,Kind::Trees)] {
        let targets=Targets(BTreeSet::from([(path.clone(),kind)]));
        let watch=Watch::start(targets,hwnd).unwrap();
        wait();
        if kind==Kind::Git {
            fs::write(meta.join("HEAD"),"ref: refs/heads/first").unwrap();
            wait();
            fs::write(meta.join("HEAD"),"ref: refs/heads/second").unwrap();
            wait();
        } else {
            let child=path.join("added");
            fs::create_dir(&child).unwrap();
            wait();
            if kind==Kind::Trees {
                fs::write(child.join("HEAD"),"ref: refs/heads/next").unwrap();
                wait();
                fs::remove_file(child.join("HEAD")).unwrap();
                wait();
            }
            fs::remove_dir(child).unwrap();
            wait();
        }
        drop(watch);
        let mut msg=MSG::default();
        while unsafe { PeekMessageW(&mut msg,Some(hwnd),CHANGED,CHANGED,PM_REMOVE).as_bool() } {}
    }
}
