//! UI 只操作本地队列。断线后仅重新订阅，不重试提交、审批、派单和关闭指令。
use crate::{codex::{Entry,Prompt,Reply,RequestKey,Event},language::tr,protocol::next_key,transport::Pipe,wire::*};
use std::{collections::HashMap,os::windows::process::CommandExt,path::{Path,PathBuf},sync::{Arc,Mutex,LazyLock,mpsc,atomic::{AtomicBool,AtomicU32,AtomicU64,Ordering::*}},thread,time::{Duration,Instant}};
use windows::Win32::{Foundation::*,UI::WindowsAndMessaging::*};

pub const NOTICE:u32=WM_APP+164;
// v7 同样用 Shutdown 确认 Detach 和彻底退出。
pub const CLOSED:usize=3;
pub const QUIT:u32=WM_APP+165;
static PARKED:Mutex<Option<String>>=Mutex::new(None);
static READY:AtomicBool=AtomicBool::new(false);
pub fn ready()->bool { READY.load(Acquire) }
pub fn restore(bind:impl FnOnce(&str)) {
    // 绑定期间不持有锁。旧连接的通知不能放行新连接的回放。
    let (pid,state)={
        let mut pending=PARKED.lock().unwrap();
        let Some(state)=pending.take() else { return };
        (PID.load(Acquire),state)
    };
    bind(&state);
    let pending=PARKED.lock().unwrap();
    if pending.is_none() && pid!=0 && PID.load(Acquire)==pid { READY.store(true,Release); }
}
static INCOMPATIBLE:AtomicBool=AtomicBool::new(false);
static REFUSED:AtomicBool=AtomicBool::new(false);
static PROTOCOL:AtomicU32=AtomicU32::new(VERSION);
pub fn protocol()->u32 { PROTOCOL.load(Acquire) }
pub fn incompatible()->bool { INCOMPATIBLE.load(Acquire) }
pub fn unavailable()->&'static str {
    if incompatible() { return upgrade_hint() }
    if REFUSED.load(Acquire) {
        return tr("后台拒绝接管，请在旧版结束任务并点彻底退出","Host refused handoff. Finish tasks and quit completely in the old version.")
    }
    tr("后台尚未连接，草稿已保留","Host unavailable. Draft kept.")
}
// 新旧后台混用：协议号相同但旧后台不报能力位。旧任务照常接回，新消息不发，避免静默沿用旧权限行为。
static CAPS:AtomicU64=AtomicU64::new(0);
static LEGACY:AtomicBool=AtomicBool::new(false);

pub fn caps()->u64 { CAPS.load(Acquire) }
/// 规则 27：本次连接已就绪（握手完成、接回结果已绑定）后确认的能力位。追加、确认中断与自动续发只认这里：
/// 断线或重连握手尚未就绪时返回原因，调用方保留草稿、不先停任何任务；主动停止与审批不经过这里。
pub fn handshake()->Result<u64,&'static str> {
    if !online() {
        return Err(tr("后台正在重新连接，尚未确认本次连接的能力。草稿已保留，没有中断任何任务；可以照常停止或审批",
            "The host is reconnecting and this connection's abilities are not confirmed yet. Draft kept and nothing was interrupted; you can still stop or approve."))
    }
    if let Some(reason)=legacy() { return Err(reason) }
    Ok(caps())
}
/// 连接断开或新连接开始握手：清掉上一次连接的能力判定，等这次连接的接回结果重新判定。
fn forget_caps() {
    CAPS.store(0,Release);
    LEGACY.store(false,Release);
}
/// 已连上但缺少新能力的后台：返回给用户看的原因。
pub fn legacy()->Option<&'static str> { LEGACY.load(Acquire).then(legacy_hint) }
pub fn legacy_hint()->&'static str {
    tr("后台是旧版本，缺少审批隔离和静默计时能力。运行中的任务不受影响，新消息未发送；请等任务结束后在旧版点彻底退出，再重新打开。",
        "The host is an older version without approval isolation or quiet tracking. Running tasks continue; new messages are not sent. Quit the old host completely after tasks finish, then reopen.")
}
/// 接回时按能力位判定。`seen` 为本次连接在 Attached 之前收到的能力位，旧后台为 None。
pub fn judge(seen:Option<u64>)->bool {
    let ok=seen.is_some_and(|c|c&crate::wire::caps::ALL==crate::wire::caps::ALL);
    CAPS.store(seen.unwrap_or(0),Release);
    LEGACY.store(!ok,Release);
    !ok
}
fn upgrade_hint()->&'static str {
    tr("旧版后台仍在运行，请等任务结束或在旧版点彻底退出","An incompatible host is running. Wait for tasks to finish or choose Quit completely in the old version.")
}
pub fn previous(id:&str) {
    let mut h=HUB.lock().unwrap();
    if h.instance.is_empty() { h.instance=id.into(); }
}
static PID:AtomicU32=AtomicU32::new(0);
pub fn host_pid()->u32 { PID.load(Acquire) }
static FRAME:AtomicU64=AtomicU64::new(0);
static EXIT:AtomicBool=AtomicBool::new(false);
static QUITTING:AtomicBool=AtomicBool::new(false);
static BUSY:AtomicBool=AtomicBool::new(true);
static HUB:LazyLock<Mutex<Hub>>=LazyLock::new(Default::default);
struct Route { tx:mpsc::Sender<Data>,cursor:Cursor,pid:Arc<AtomicU32>,host:String }
// 按原请求序号写管道。发送前的准备工作在写线程等待，不持有 Hub 锁。
pub type BeforeSend=Box<dyn FnOnce()+Send>;
type Outgoing=(Command,Option<BeforeSend>);
#[derive(Default)]
struct Hub {
    routes:HashMap<u64,Route>,instance:String,req:u64,out:Option<mpsc::Sender<Outgoing>>,
}
impl Hub {
    fn send(&mut self,id:u64,turn:u64,action:Action)->bool {
        self.enqueue(id,turn,action,None)
    }
    fn enqueue(&mut self,id:u64,turn:u64,action:Action,before:Option<BeforeSend>)->bool {
        self.req+=1;
        self.out.as_ref().is_some_and(|out|out.send((Command { instance:self.instance.clone(),req_id:self.req,session_id:id,turn_id:turn,action },before)).is_ok())
    }
}
fn post(code:usize) {
    let frame=FRAME.load(Acquire);
    if frame!=0 { unsafe { let _=PostMessageW(Some(HWND(frame as _)),NOTICE,WPARAM(code),LPARAM(0)); } }
}
pub fn window(hwnd:HWND) {
    FRAME.store(hwnd.0 as u64,Release);
    control(Action::Window(hwnd.0 as u64));
}
pub fn control(action:Action)->bool { HUB.lock().unwrap().send(0,0,action) }
pub fn busy()->bool { BUSY.load(Acquire) }
pub fn leaving() { EXIT.store(true,Release); }
pub fn quitting() { QUITTING.store(true,Release); }
pub fn online()->bool { ready() && !EXIT.load(Acquire) && HUB.lock().unwrap().out.is_some() }

#[cfg(test)]
mod tests {
    // 规则 27：旧后台不报能力位，或能力不全，都判为旧版并给出明确原因；新后台放行。
    #[test]
    fn hosts_without_the_new_abilities_are_named_and_a_reconnect_forgets_them_until_the_handshake_is_ready() {
        use crate::wire::caps::*;
        assert!(super::judge(None) && super::legacy().is_some());
        assert!(super::judge(Some(QUIET|SPACE)) && super::legacy().is_some(),"缺权限隔离仍是旧版");
        assert!(!super::judge(Some(ALL)) && super::legacy().is_none() && super::caps()==ALL);
        // 规则 27：断线重连清掉上一次连接的能力；握手就绪前追加、确认中断与自动续发都拿不到能力，只能保留草稿、不先停。
        // （与上面共用进程级能力位，放在同一个用例里顺序执行。）
        assert!(!super::judge(Some(ALL|STEER)) && super::caps()&STEER!=0);
        super::forget_caps();
        assert_eq!(super::caps(),0,"断线后不沿用上次的能力");
        assert!(super::legacy().is_none(),"能力未知不等于旧后台，不提前结束重放保护");
        // 测试进程没有就绪的后台连接：握手未就绪，一律拒绝并说明原因。
        assert!(!super::ready());
        let reason=super::handshake().unwrap_err();
        assert!(reason.contains("重新连接") || reason.contains("reconnecting"),"{reason}");
        let c=super::Client::resume(9,3,0,super::instance());
        assert!(!c.steer(3,crate::codex::Prompt { text:"追加".into(),images:Vec::new() }),"握手未就绪不投递追加");
    }
}
// 只有存档成功后才能确认终态，失败时保留回执，下一次保存继续确认。
static RECEIPTS:Mutex<Vec<(u64,u64,u64,u64)>>=Mutex::new(Vec::new());
pub fn receipt(id:u64,turn:u64,seq:u64,write:u64) { RECEIPTS.lock().unwrap().push((id,turn,seq,write)); }
static CONSUMED:Mutex<Vec<(u64,u64,u64)>>=Mutex::new(Vec::new());
pub fn consumed(id:u64,turn:u64,after:u64) { CONSUMED.lock().unwrap().push((id,turn,after)); }
// 有终态回执等本次落盘时，即使正文相同也不能省略写入。
pub fn needs_save()->bool { !RECEIPTS.lock().unwrap().is_empty() || !CONSUMED.lock().unwrap().is_empty() }

pub fn saved(write:u64) {
    CONSUMED.lock().unwrap().retain(|&(id,turn,after)|{
        if after>write { return true }
        if let Ok(path)=crate::receipt::file(id,turn) { let _=std::fs::remove_file(path); }
        false
    });
    RECEIPTS.lock().unwrap().retain(|&(id,turn,seq,after)|after>write || !HUB.lock().unwrap().send(id,turn,Action::AckTurn(seq)));
}
pub fn instance()->String { HUB.lock().unwrap().instance.clone() }

pub struct Client {
    pub events:mpsc::Receiver<Data>,pub id:u64,pub turn:u64,pid:Arc<AtomicU32>,
}
impl Client {
    pub fn resume(id:u64,turn:u64,pane:u64,host:String)->Self {
        let (tx,events)=mpsc::channel();
        let pid=Arc::new(AtomicU32::new(0));
        let mut hub=HUB.lock().unwrap();
        let cursor=Cursor { session_id:id,turn_id:turn,pane,last_seq:0 };
        hub.routes.insert(id,Route { tx,cursor,pid:pid.clone(),host });
        Self {id,turn,events,pid}
    }
    pub fn launch(dir:Option<PathBuf>)->Self {
        let c=Self::resume(next_key(),0,0,instance());
        if let Some(d)=dir { c.post(Action::Connect(d)); }
        c
    }
    pub fn fork_at(&self,dir:&Path)->Option<Self> { Some(Self::launch(Some(dir.into()))) }
    pub fn process(&self)->Arc<AtomicU32> { self.pid.clone() }
    fn post(&self,action:Action)->bool {
        let mut hub=HUB.lock().unwrap();
        hub.routes.get(&self.id).is_some_and(|r|r.host==hub.instance) && hub.send(self.id,self.turn,action)
    }
    pub fn begin(&mut self,turn:u64,start:Start,before:Option<BeforeSend>)->bool {
        let mut h=HUB.lock().unwrap();
        let pane=start.pane;
        if !h.enqueue(self.id,turn,Action::Start(start),before) { return false }
        let host=h.instance.clone();
        let r=h.routes.get_mut(&self.id).unwrap();
        r.host=host;
        r.cursor=Cursor { session_id:self.id,turn_id:turn,last_seq:0,pane };
        self.turn=turn;
        BUSY.store(true,Release);
        true
    }
    pub fn host(&self)->String { HUB.lock().unwrap().routes.get(&self.id).map(|r|r.host.clone()).unwrap_or_default() }
    pub fn next(&self)->Result<Data,mpsc::TryRecvError> {
        if !ready() { return Err(mpsc::TryRecvError::Empty) }
        let data=self.events.try_recv()?;
        let hub=HUB.lock().unwrap();
        if hub.routes.get(&self.id).is_none_or(|r|r.host!=hub.instance) { return Ok(Data::Missing) }
        Ok(data)
    }
    pub fn inspect(&self)->bool { self.post(Action::Inspect) }
    pub fn list(&self)->bool { self.post(Action::List) }
    pub fn open(&self,e:Entry)->bool { self.post(Action::Open(e)) }
    pub fn reopen(&self,id:&str)->bool { self.post(Action::Reopen(id.into())) }
    pub fn new_thread(&self) { self.post(Action::New); }
    pub fn stop(&self) { self.post(Action::Stop); }
    /// 旧 Host 不接受运行中追加；重连握手尚未就绪时也不发（不能按上一次连接的能力投递）。界面另有统一检查。
    pub fn steer(&self,turn:u64,p:Prompt)->bool { self.turn==turn && handshake().is_ok() && self.post(Action::Steer(p)) }
    pub fn reply(&self,k:RequestKey,r:Reply)->bool { self.post(Action::Decide(k,r)) }
    pub fn read_receipt(&self,e:Entry)->impl FnOnce(Result<(),String>)+use<> {
        let (id,t)=(self.id,self.turn);
        move |r|{ HUB.lock().unwrap().send(id,t,Action::Read(e,r.err())); }
    }
    pub fn shutdown_workspace(&self) { /* 服务由 Host 在空闲或彻底退出时关闭。 */ }
}
impl Drop for Client {
    fn drop(&mut self) {
        let mut h=HUB.lock().unwrap();
        h.routes.remove(&self.id);
        if !EXIT.load(Acquire) { h.send(self.id,self.turn,Action::Close); }
    }
}

pub fn models(refresh:bool)->Result<Vec<crate::codex::usage::Model>,&'static str> {
    let c=Client::launch(None);
    if c.post(Action::Models(refresh)) && let Ok(Data::Event(Event::Models(models)))=c.events.recv_timeout(Duration::from_secs(35)) { return Ok(models) }
    Err(tr("无法读取 Gemini 模型，请检查后台和登录状态","Cannot load Gemini models. Check the host and sign-in."))
}

fn writer(pipe:Arc<Pipe>,rx:mpsc::Receiver<Outgoing>) {
    while let Ok((c,before))=rx.recv() {
        if let Some(prepare)=before { prepare(); }
        let b=c.encode();
        if b.len()>MAX_FRAME {
            if let Some(r)=HUB.lock().unwrap().routes.get(&c.session_id) { let _=r.tx.send(Data::Event(Event::Failed(tr("消息超过 128 MB","Message exceeds 128 MB").into()))); }
        } else if pipe.write(&b).is_none() { break }
    }
}
// 仅供显式隔离的双进程验收，记录序号和工具增量长度，不记录正文或路径。
fn sequence_log()->Option<std::io::BufWriter<std::fs::File>> {
    if std::env::var_os("DECKLINE_HOST_PIPE").is_none() || std::env::var_os("DECKLINE_TEST_SEQ").is_none() { return None }
    let root=PathBuf::from(std::env::var_os("DECKLINE_DATA_DIR")?);
    if !root.is_absolute() { return None }
    let file=std::fs::File::create_new(root.join(format!("seq-{}.log",std::process::id()))).ok()?;
    Some(std::io::BufWriter::new(file))
}

fn connect(pipe:Arc<Pipe>)->Option<()> {
    let pid=pipe.peer(false)?;
    let Some(hello)=pipe.read::<Hello>(5000) else {
        // 旧目录的后台可能在发版本号前拒绝新目录，退避并让用户看见原因。
        if !REFUSED.swap(true,AcqRel) { post(1); }
        thread::sleep(Duration::from_secs(2));
        return None
    };
    if hello.pid!=pid || windows::core::GUID::try_from(hello.host_instance_id.as_str()).is_err() { return None }
    PROTOCOL.store(hello.protocol_version,Release);
    if hello.protocol_version!=VERSION {
        INCOMPATIBLE.store(true,Release);
        post(1);
        drop(pipe);
        // 只等这个已校验的后台退出，不再反复打开它的管道。
        use windows::Win32::System::Threading::*;
        unsafe {
            if let Ok(process)=OpenProcess(PROCESS_SYNCHRONIZE,false,pid) {
                let _=WaitForSingleObject(process,INFINITE);
                let _=CloseHandle(process);
            } else { thread::sleep(Duration::from_secs(5)); }
        }
        return None
    }

    let host=hello.host_instance_id;
    // 新连接从「能力未确认」开始，收到这次的接回结果才重新判定。
    forget_caps();
    pipe.write(&Hello {protocol_version:VERSION,host_instance_id:host.clone(),pid:std::process::id()}.encode())?;
    let (tx,rx)=mpsc::channel();
    let sink=pipe.clone();
    thread::spawn(move ||writer(sink,rx));
    {
        let mut hub=HUB.lock().unwrap();
        let previous=if hub.instance.is_empty() { hub.routes.values().find(|r|!r.host.is_empty()).map(|r|r.host.clone()).unwrap_or_default() } else { hub.instance.clone() };
        let cursors=hub.routes.values().filter_map(|r|{
            if r.host!=previous { let _=r.tx.send(Data::Missing); return None }
            // 规则 19：每次重连都重新开启重放保护，游标之后重放的旧事件不当作新进度。
            let _=r.tx.send(Data::Replay);
            let c=&r.cursor;
            Some(Cursor {session_id:c.session_id,turn_id:c.turn_id,pane:c.pane,last_seq:c.last_seq})
        }).collect();
        hub.instance=host.clone();
        hub.out=Some(tx);
        hub.send(0,0,Action::Attach { previous,frame:FRAME.load(Acquire),cursors });
        hub.send(0,0,Action::Language(crate::language::is_en()));
        hub.send(0,0,Action::Status);
    }
    let mut audit=sequence_log();
    let mut seen=None;
    while let Some(packet)=pipe.receive::<Packet>() {
        if packet.instance!=host { break }
        if packet.session_id==0 {
            match packet.data {
                Data::Caps(bits)=>seen=Some(bits),
                Data::Attached(checkpoint)=>{
                    INCOMPATIBLE.store(false,Release);
                    REFUSED.store(false,Release);
                    let old=judge(seen);
                    PID.store(pid,Release);
                    *PARKED.lock().unwrap()=Some(checkpoint);
                    post(0);
                    if old { post(7); }
                }
                Data::Shutdown=>{ leaving(); post(CLOSED); break }
                Data::Busy(b)=>{ BUSY.store(b,Release); post(4); }
                _=>{}
            }
            continue
        }
        if let Some(log)=&mut audit {
            use std::io::Write;
            let bytes=match &packet.data { Data::Event(Event::ToolOutput{delta,..})=>delta.len(),_=>0 };
            let _=writeln!(log,"{} {} {} {}",packet.session_id,packet.turn_id,packet.seq,bytes);
        }
        let mut h=HUB.lock().unwrap();
        let Some(r)=h.routes.get_mut(&packet.session_id) else { continue };
        if packet.turn_id!=r.cursor.turn_id { continue }
        if matches!(packet.data,Data::Reset) { r.cursor.last_seq=0; }
        if packet.seq!=0 {
            if packet.seq<=r.cursor.last_seq { continue }
            r.cursor.last_seq=packet.seq;
        }
        if let Data::Process(pid)=packet.data { r.pid.store(pid,Release); continue }
        if matches!(packet.data,Data::Event(Event::Done|Event::Stopped|Event::Failed(_)|Event::Closed(_))) && packet.seq!=0 {
            let _=r.tx.send(Data::Receipt(packet.seq));
        }
        let wake=matches!(packet.data,Data::Missing|Data::Event(Event::Closed(_)));
        let _=r.tx.send(packet.data);
        if wake { post(5); }
    }
    None
}
pub fn start(frame:HWND) {
    FRAME.store(frame.0 as u64,Release);
    thread::spawn(||{
        let mut attempt=None;
        loop {

            match Pipe::open() {
                Ok(pipe)=>{
                    connect(pipe);
                    {
                        let mut pending=PARKED.lock().unwrap();
                        *pending=None;
                        PID.store(0,Release);
                        READY.store(false,Release);
                    }
                    forget_caps();
                    HUB.lock().unwrap().out=None;
                    BUSY.store(true,Release);
                    if EXIT.load(Acquire) { return }
                    if QUITTING.swap(false,AcqRel) { post(6); }
                    attempt=None;
                }
                Err(e) if e.code()==ERROR_FILE_NOT_FOUND.to_hresult() && attempt.is_none_or(|a:Instant|a.elapsed()>Duration::from_secs(5))=>{
                    attempt=Some(Instant::now());
                    if EXIT.load(Acquire) { return }
                    let exe=std::env::current_exe().unwrap().with_file_name("deckline-host.exe");
                    if std::process::Command::new(exe).creation_flags(0x08000000).spawn().is_err() { post(2); }
                }
                Err(_)=>{}
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
    thread::spawn(||loop {
        thread::sleep(Duration::from_secs(2));
        control(Action::Status);
    });
}
