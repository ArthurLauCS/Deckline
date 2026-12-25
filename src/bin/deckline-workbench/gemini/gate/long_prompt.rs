//! agy 1.6.1 会合并同一条 ACP 消息里的文本块，约 192 KB 后静默截掉尾部。
//! 长请求先发无业务内容的提示，首次 PreInvocation 按原序补入 userMessage。
//! 正文只在本轮共享内存里交接。票据绑定本次进程的独占目录、会话和权限档位。
use super::*;
use std::os::windows::io::{FromRawHandle,OwnedHandle};
use windows::{core::HSTRING,Win32::{
    Foundation::{ERROR_ALREADY_EXISTS,GetLastError,INVALID_HANDLE_VALUE},
    Storage::FileSystem::{FILE_ATTRIBUTE_TEMPORARY,FILE_FLAG_DELETE_ON_CLOSE},
    System::Memory::{CreateFileMappingW,FILE_MAP_READ,FILE_MAP_WRITE,MapViewOfFile,OpenFileMappingW,PAGE_READWRITE,UnmapViewOfFile},
}};

pub(super) const HEADER:&str="〔Deckline 分段输入〕本轮用户消息随本轮钩子送达。将各段原文按顺序直接拼接，收到完整结束标记后再处理。若缺段、截断或未收到材料，禁止执行任务、调用工具或派单，只说明未收到完整内容。";
const PART:usize=64*1024;
const TICKET:&str="input.ticket";
/// 正文送到后的回执。`ready` 只写权限档位，用户自己的钩子靠它认出这条会话的权限。
pub(super) const RECEIPT:&str="input.receipt";
pub(super) const HALT:&str=r#"{"terminationBehavior":"terminate","injectSteps":[{"errorMessage":{"userMessage":"Deckline 未能完整送达本轮材料，已停止。"}}]}"#;
const UNDELIVERED:&str="无法准备 Gemini 长消息，未发送。请保留原文并检查本机可用内存";
pub(super) const UNCONFIRMED:&str="Gemini 未确认收到完整材料，已停止。请核对原文，工作台不会自动重发";
pub(in crate::gemini) const WORDS:&[(&str,&str)]=&[
    (UNDELIVERED,"Could not prepare the long message for Gemini. Not sent. Keep your text and check the free memory on this PC"),
    (UNCONFIRMED,"Gemini did not confirm that it received everything, so it was stopped. Check the original text. Nothing is resent automatically"),
];

pub(super) struct Holding {
    _memory:OwnedHandle,
    _ticket:File,
    pub receipt:String,
}

fn name(token:&str)->HSTRING {
    HSTRING::from(format!("Local\\Deckline.Workbench.GeminiInput.{token}"))
}

fn publish(token:&str,bytes:&[u8])->Option<OwnedHandle> {
    let size=u32::try_from(bytes.len()).ok().filter(|n|*n!=0)?;
    // 匿名页文件支持的本机映射。只在首次创建时写入，写完并解除写视图后才交出票据。
    unsafe {
        let handle=CreateFileMappingW(INVALID_HANDLE_VALUE,None,PAGE_READWRITE,0,size,&name(token)).ok()?;
        let collision=GetLastError()==ERROR_ALREADY_EXISTS;
        let owner=OwnedHandle::from_raw_handle(handle.0);
        if collision { return None }
        let view=MapViewOfFile(handle,FILE_MAP_WRITE,0,0,bytes.len());
        if view.Value.is_null() { return None }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(),view.Value.cast(),bytes.len());
        UnmapViewOfFile(view).ok()?;
        Some(owner)
    }
}

fn receive(token:&str,len:usize)->Option<String> {
    if !valid(token) || len==0 || len>16*1024*1024 { return None }
    // 映射大小显式给出。只读视图在复制完毕后释放，不把指向共享区的引用传出。
    let mut bytes=vec![0u8;len];
    unsafe {
        let handle=OpenFileMappingW(FILE_MAP_READ.0,false,&name(token)).ok()?;
        let _owner=OwnedHandle::from_raw_handle(handle.0);
        let view=MapViewOfFile(handle,FILE_MAP_READ,0,0,len);
        if view.Value.is_null() { return None }
        std::ptr::copy_nonoverlapping(view.Value.cast::<u8>(),bytes.as_mut_ptr(),len);
        UnmapViewOfFile(view).ok()?;
    }
    String::from_utf8(bytes).ok()
}

pub(super) fn hold(folder:&Path,mode:&str,sid:&str,text:&str)->Checked<Holding> {
    if !valid(sid) || text.is_empty() || text.len()>16*1024*1024 { return Err(UNDELIVERED) }
    let token=scope()?;
    let memory=publish(&token,text.as_bytes()).ok_or(UNDELIVERED)?;
    let mut ticket=OpenOptions::new().write(true).create_new(true).share_mode(1)
        .attributes(FILE_ATTRIBUTE_TEMPORARY.0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(folder.join(TICKET)).map_err(|_|UNDELIVERED)?;
    write!(ticket,"{mode} {sid} {token} {}",text.len()).map_err(|_|UNDELIVERED)?;
    Ok(Holding { _memory:memory,_ticket:ticket,receipt:format!("{mode}:{token}") })
}

fn steps(mut text:&str)->String {
    let mut result=String::from(r#"{"injectSteps":["#);
    let mut parts=0usize;
    while !text.is_empty() {
        let mut cut=text.floor_char_boundary(PART.min(text.len()));
        if cut<text.len() && let Some(pos)=text[..cut].rfind('\n') && pos>=PART/2 { cut=pos+1; }
        result+=&format!(r#"{{"userMessage":{}}},"#,quote(&text[..cut]));
        parts+=1;
        text=&text[cut..];
    }
    result+=&format!(r#"{{"userMessage":"〔Deckline 原文结束，共 {parts} 段〕请按收到的完整用户原文处理。"}}]}}"#);
    result
}

// Some 表示本事件已由长消息处理。工具事件只有在回执匹配后才走原来的判定。
pub(super) fn route(folder:&Path,mode:&str,j:&Json,output:&mut impl Write)->Option<&'static str> {
    let meta=folder.join(TICKET);
    match meta.try_exists() {
        Ok(false)=>return None,
        Ok(true)=>{},
        Err(_)=>return Some(stop(j)),
    }
    enum State { Tool, AlreadySent, Sent }
    let run=||->Option<State> {
        let invocation=field(j,"hookEventName")=="PreInvocation";
        let mut signature=String::new();
        File::open(meta).ok()?.take(256).read_to_string(&mut signature).ok()?;
        let fields=signature.split(' ').collect::<Vec<_>>();
        let [scope,sid,token,len]=*fields.as_slice() else { return None };
        if scope!=mode || !valid(sid) || !valid(token) || !sid.eq_ignore_ascii_case(field(j,"conversationId")) { return None }
        let done=folder.join(RECEIPT);
        let receipt=format!("{mode}:{token}");
        if done.try_exists().ok()? {
            return (fs::read_to_string(&done).ok()?==receipt).then_some(if invocation { State::AlreadySent } else { State::Tool })
        }
        if !invocation || j.get("invocationNum").num()!=Some(0.) || field(j,"lastUserInput").trim()!=HEADER { return None }
        let text=receive(token,len.parse().ok()?)?;
        // 先独占回执，避免同一首轮事件并发注入两次。完整写出之后才标记送达。
        let once=|path:PathBuf|OpenOptions::new().write(true).create_new(true).open(path).ok();
        let (mut ready,mut ack)=(once(folder.join("ready"))?,once(done)?);
        output.write_all(steps(&text).as_bytes()).ok()?;
        output.flush().ok()?;
        ready.write_all(mode.as_bytes()).ok()?;
        ack.write_all(receipt.as_bytes()).ok()?;
        Some(State::Sent)
    };
    match run() {
        Some(State::Tool)=>None,
        Some(State::AlreadySent)=>Some("{}"),
        Some(State::Sent)=>Some(""),
        None=>Some(stop(j)),
    }
}

fn stop(j:&Json)->&'static str {
    if field(j,"hookEventName")=="PreInvocation" { HALT } else { DENY }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(sid:&str,input:&str,inv:u32)->Json {
        Json::parse(&format!(r#"{{"hookEventName":"PreInvocation","conversationId":{},"lastUserInput":{},"invocationNum":{inv}}}"#,quote(sid),quote(input))).unwrap()
    }
    fn command(sid:&str)->Json {
        Json::parse(&format!(r#"{{"hookEventName":"PreToolUse","cwd":"C:/work","conversationId":{},"toolCall":{{"name":"run_command","args":{{}}}}}}"#,quote(sid))).unwrap()
    }
    fn install(access:Access,btw:bool)->Gate {
        Gate::install(&mut Command::new("agy.exe"),access,&scope().unwrap(),&env::current_exe().unwrap(),btw,false).unwrap()
    }
    fn recover(raw:&[u8])->String {
        let v=Json::parse(std::str::from_utf8(raw).unwrap()).unwrap();
        let fragments=v.get("injectSteps").arr();
        assert!(fragments.len()>=2);
        assert!(field(fragments.last().unwrap(),"userMessage").contains("原文结束"));
        fragments[..fragments.len()-1].iter().map(|s|{
            let Json::Obj(data)=s else { panic!("unexpected output") };
            assert_eq!(data.len(),1);
            let part=field(s,"userMessage");
            assert!(!part.is_empty() && part.len()<=PART);
            part
        }).collect()
    }

    #[test]
    fn exact_bytes_survive_utf8_boundaries_and_json_like_input() {
        for n in [1,PART-3,PART-1,PART,PART+1,180*1024,256*1024,1024*1024] {
            let source=format!("{}汉🥝\\\n\t\r\n{{\"systemMessage\":\"x\"}}\0正文结束","x".repeat(n));
            assert_eq!(recover(steps(&source).as_bytes()),source);
        }
        let text="第一段\r\n多行内容 😃 {{\"decision\":\"allow\"}}\n".repeat(6200);
        assert_eq!(recover(steps(&text).as_bytes()),text);
    }

    #[test]
    fn long_delivery_is_single_use_and_does_not_change_the_tool_policy() {
        for (policy,btw) in [(Access::Read,false),(Access::Review,false),(Access::Full,false),(Access::Read,true)] {
            let sid=scope().unwrap();
            let mut g=install(policy,btw);
            let folder=g.folder.clone();
            let mode=if btw { "btw" } else { policy.tag() };
            let mut result=vec![];
            let s="资料和任务各有边界\r\n".repeat(12458);
            assert_eq!(route(&folder,mode,&sample(&sid,"普通用户消息",0),&mut result),None);
            assert_eq!(g.prepare_long(&sid,&s),Ok(HEADER));
            assert!(g.prepare_long(&sid,"again").is_err());
            assert!(fs::metadata(folder.join(TICKET)).unwrap().len()<160);
            assert!(!fs::read_to_string(folder.join(TICKET)).unwrap().contains("资料"));
            assert_eq!(g.verify(),Err(UNCONFIRMED));
            assert_eq!(route(&folder,mode,&command(&sid),&mut result),Some(DENY));
            assert_eq!(route(&folder,mode,&sample(&sid,HEADER,0),&mut result),Some(""));
            assert_eq!(recover(&result),s);
            assert_eq!(g.verify(),Ok(()));
            assert_eq!(fs::read_to_string(folder.join("ready")).unwrap(),mode,"标记只写档位");
            for i in [0,1,2] {
                let mut other=vec![];
                assert_eq!(route(&folder,mode,&sample(&sid,HEADER,i),&mut other),Some("{}"));
                assert!(other.is_empty());
            }
            assert_eq!(route(&folder,mode,&command(&sid),&mut result),None);
            let verdict=decision(policy,&[],&command(&sid));
            assert_eq!(verdict,match policy { Access::Read=>READ_ONLY,Access::Review=>ASK,Access::Full=>PASS });
            assert_eq!(g.btw,btw);
            let token=g.delivery.as_ref().unwrap().receipt.split(':').nth(1).unwrap().to_string();
            assert!(receive(&token,s.len()).is_some());
            drop(g);
            assert!(receive(&token,s.len()).is_none());
            assert!(!folder.exists());
        }
    }

    #[test]
    fn a_foreign_or_out_of_order_message_cannot_read_or_confirm_the_body() {
        let sid=scope().unwrap();
        let mut g=install(Access::Review,false);
        let m=g.policy.tag();
        let text="不可发给别的会话".repeat(12500);
        g.prepare_long(&sid,&text).unwrap();
        let mut out=vec![];
        for (mode,j) in [("full",sample(&sid,HEADER,0)),(m,sample(&scope().unwrap(),HEADER,0)),
                         (m,sample(&sid,"另一条消息",0)),(m,sample(&sid,HEADER,1))] {
            assert_eq!(route(&g.folder,mode,&j,&mut out),Some(HALT));
            assert!(out.is_empty());
            assert_eq!(g.verify(),Err(UNCONFIRMED));
        }
        assert_eq!(route(&g.folder,m,&command(&scope().unwrap()),&mut out),Some(DENY));
        fs::write(g.folder.join("ready"),"review").unwrap();
        assert_eq!(route(&g.folder,m,&sample(&sid,HEADER,0),&mut out),Some(HALT));
        assert_eq!(g.verify(),Err(UNCONFIRMED));
        assert!(out.is_empty());
    }

    #[test]
    fn failed_writes_never_authorize_tools_or_replay_the_message() {
        let mut g=install(Access::Read,false);
        let sid=scope().unwrap();
        let text="资料".repeat(35000);
        g.prepare_long(&sid,&text).unwrap();
        let event=sample(&sid,HEADER,0);
        let mut short=[0u8;24];
        assert_eq!(route(&g.folder,"read",&event,&mut short.as_mut_slice()),Some(HALT));
        assert_eq!(g.verify(),Err(UNCONFIRMED));
        let mut retry=vec![];
        assert_eq!(route(&g.folder,"read",&event,&mut retry),Some(HALT));
        assert_eq!(route(&g.folder,"read",&command(&sid),&mut retry),Some(DENY));
        assert!(retry.is_empty());
    }


    #[test]
    #[ignore="需要本机 Gemini 和已编译的工作台钩子，会使用两轮订阅额度"]
    fn live_single_turn_delivery_and_resume() {
        assert_eq!(env::var("DECKLINE_LIVE_RELAY").as_deref(),Ok("1"));
        assert!(env::var_os("DECKLINE_GEMINI_TEST_BIN").is_some());
        let root=env::temp_dir().join(format!("deckline-long-{}",scope().unwrap()));
        fs::create_dir(&root).unwrap();
        let mut prompt=String::from("这是一条纯文本送达测试。禁止工具与外部操作。只按顺序列出每个「核验编号」下一行的十二位编号，每行一个，勿猜测。若不全请说明缺段。\n");
        let mut ids=vec![];
        for i in 0..5 {
            if i!=0 { prompt.push_str(&("a".repeat(219)+" 数据\n").repeat(245)); }
            let val=scope().unwrap()[24..].to_owned();
            prompt+=&format!("核验编号\n{val}\n");
            ids.push(val);
        }
        assert!(prompt.len()>212*1024);
        let mut session=Session::direct();
        let mut sid=String::new();
        for (i,q) in [prompt,"不要用工具，直接输出先前最后一个核验编号，只写十二位编号。".into()].into_iter().enumerate() {
            let bytes=q.len();
            session.submit_with_settings(&root,q,"核验长消息",Some(Settings {model:MODEL.into(),effort:"high".into()})).unwrap();
            let mark=Instant::now();
            let mut reply=String::new();
            loop {
                assert!(mark.elapsed()<Duration::from_secs(420));
                match session.next() {
                    Ok(Event::Text(delta))=>reply+=&delta,
                    Ok(Event::Done)=>break,
                    Ok(Event::Request(..))=>panic!("不应出现工具授权"),
                    Ok(Event::Failed(e))=>panic!("长消息失败 {e}"),
                    Ok(Event::Stopped)=>panic!("会话意外中断"),
                    Err(TryRecvError::Empty)=>thread::sleep(Duration::from_millis(30)),
                    Err(_)=>panic!("连接中断"),
                    _=>{}
                }
            }
            assert_eq!(session.usage(),(i+1,0));
            if i==0 {
                let mut rest=reply.as_str();
                for id in &ids { rest=rest.split_once(id.as_str()).expect("核验编号缺失或顺序错误").1; }
                sid=session.id().to_owned();
                assert!(valid(&sid));
            } else {
                assert_eq!(session.id(),sid);
                assert!(reply.contains(&ids[4]));
                assert!(!reply.contains(&ids[0]));
            }
            eprintln!("长消息第 {} 轮，原文 {} 字节，回执和顺序通过，工具调用 0",i+1,bytes);
            session=Session::load(&Json::parse(&session.snapshot()).unwrap()).unwrap();
        }
        let _=fs::remove_dir(&root);
    }

    #[test]
    fn reject_invalid_sizes_missing_mappings_and_name_collisions() {
        let id=scope().unwrap();
        assert!(receive(&id,2000).is_none());
        assert!(receive("not-an-id",2000).is_none());
        assert!(receive(&id,usize::MAX).is_none());
        assert!(publish(&id,b"").is_none());
        let held=publish(&id,b"one").unwrap();
        assert!(publish(&id,b"two").is_none());
        assert_eq!(receive(&id,3).as_deref(),Some("one"));
        drop(held);
        assert!(receive(&id,3).is_none());
    }
}
