use super::*;

#[test]
fn preset_and_tab_menu_use_existing_slots_without_connecting() {
    let (_window,[left,right])=pair();
    for (pane,list) in [(left,&["Claude","Codex"][..]),(right,&["Gemini"][..])] { pane.inspect(|a|a.preset(list,false)); pane.draw(); }
    left.inspect(|a|{
        assert_eq!(a.sessions.active,0);
        assert_eq!(a.chat.agent(),"Claude");
        assert_eq!(a.slot(1).agent(),"Codex");
        assert!(!a.chat.claude.as_ref().unwrap().started() && a.slot(1).client.is_none());
        a.draft.replace("原草稿");
    });
    right.inspect(|a|assert_eq!(a.chat.agent(),"Gemini"));
    let menu=|vk|assert!(sidebar::menu::input(&MSG { message:WM_KEYDOWN,wParam:WPARAM(vk),..Default::default() }));
    let x=left.inspect(|a|a.header_layout(a.size.0 as f32/a.scale).add);
    left.click(x as i32+12,18);
    // 鼠标打开的菜单不预选，首个方向键只亮出第 0 行。
    for key in [40,40,40,13,40,13] { menu(key); }
    left.draw();
    left.inspect(|a|{
        assert_eq!(a.chat.agent(),"Gemini");
        assert_eq!(a.chat.access,Permission::Review);
        a.draft.replace("第三个标签");
        for _ in 0..6 { assert!(a.create_slot()); }
        for w in [446.,520.,606.,960.] {
            a.place_header(w,96).unwrap();
            let l=a.header_layout(w);
            assert_eq!(l.first+l.count,9);
            for i in l.first..l.first+l.count {
                let [x,y,width,_]=l.tab(i);
                assert!(x>=0. && x+width<=l.add);
                assert_eq!(a.header_hit(w,x+21.,y+12.),Some(tabs::Hit::Tab(i)));
            }
            assert_eq!(a.header_hit(w,l.add+8.,14.),Some(tabs::Hit::Add));
            assert!(l.view== (if l.back { 40. } else { 16. }) && l.tools+60.<=w);
        }
        a.select_slot(0);
        assert_eq!(a.draft.text(),"原草稿");
        a.cycle(false);
        assert_eq!(a.chat.agent(),"Codex");
        a.cycle(false);
        assert_eq!(a.draft.text(),"第三个标签");
    });
    left.draw();
    let point=left.inspect(|a|{
        let l=a.header_layout(a.size.0 as f32/a.scale);
        let x=(l.tab(a.sessions.active)[0]+24.)*a.scale;
        LPARAM((((17.*a.scale) as isize)<<16)|x as isize)
    });
    for count in [8,7] {
        unsafe { SendMessageW(left.hwnd,WM_MBUTTONDOWN,None,Some(point)); }
        left.inspect(|a|assert_eq!(a.sessions.others.len(),count));
    }
    right.inspect(|a|assert!(a.sessions.others.is_empty()));
}

#[test]
#[ignore="真实 Claude 和 Codex，两个独立目录各开两条临时会话，只发送固定代号"]
fn live_mixed_idle() {
    assert_eq!(std::env::var("DECKLINE_LIVE_CODEX").as_deref(),Ok("1"));
    let root=std::path::PathBuf::from(std::env::var_os("DECKLINE_MIXED_FIXTURE").unwrap());
    let dirs=[root.join("one"),root.join("two")];
    assert!(dirs.iter().all(|p|p.is_dir()));
    let (_window,_)=pair();
    let home=current().unwrap().dir.clone();
    let mut panes=Vec::new();
    for dir in &dirs {
        activate(dir).unwrap();
        let [left,right]=current().unwrap().panes;
        left.inspect(|a|a.fresh(true));
        open_claude(right);
        panes.extend([left,right]);
    }
    let codes=["LAKE-751","PINE-814","BIRD-362","ROCK-235"];
    let idle=std::env::var("DECKLINE_IDLE_SECONDS").ok().and_then(|s|s.parse().ok()).unwrap_or(300);
    for round in 0..2 {
        for (i,pane) in panes.iter().enumerate() {
            pane.inspect(|a|{
                assert_eq!(a.directory,dirs[i/2]);
                assert_eq!(activity(a),[0,0,0],"发送前，第 {i} 栏 · {}",a.chat.status);
                let prompt=if round==0 { format!("记住代号 {}。本次不调用工具，只回复这个代号。",codes[i]) }
                    else { "不调用工具，只回复我上一条消息中的代号。".into() };
                a.draft.replace(&prompt);
                a.submit(a.hwnd);
                assert!(a.chat.busy,"{}",a.info);
                a.draft.replace(&format!("草稿{i}"));
            });
        }
        activate(&home).unwrap();
        let start=Instant::now();
        while panes.iter().any(|p|p.inspect(|a|a.chat.polling())) {
            assert!(start.elapsed()<Duration::from_secs(120));
            for p in &panes { p.inspect(|a|a.poll(a.hwnd)); }
            thread::sleep(Duration::from_millis(20));
        }
        for (i,pane) in panes.iter().enumerate() {
            pane.inspect(|a|{
                assert!(a.chat.complete,"第 {i} 栏 · {} · {}",a.chat.status,a.chat.subject);
                let text=a.chat.last_reply.as_deref().unwrap();
                let matches=codes.iter().map(|s|text.contains(s)).collect::<Vec<_>>();
                assert!(matches[i] && matches.iter().filter(|m|**m).count()==1,"第 {i} 栏代号匹配 {matches:?}，回复长度 {}",text.len());
                assert_eq!(activity(a),[0,1,0],"后台完成，第 {i} 栏 · {}",a.chat.status);
                assert_eq!(a.draft.text(),format!("草稿{i}"));
            });
        }
        for dir in &dirs { activate(dir).unwrap(); }
        for (i,p) in panes.iter().enumerate() { p.inspect(|a|assert_eq!(activity(a),[0,0,0],"阅读后，第 {i} 栏")); }
        eprintln!("第 {} 轮四路回复、会话归属、未读及草稿核对通过，耗时 {:?}",round+1,start.elapsed());
        if round==0 {
            eprintln!("保持四路空闲 {idle} 秒");
            thread::sleep(Duration::from_secs(idle));
        }
    }
}

fn pair()->(TestWindow,[Pane;2]) {
    let (frame,panes)=build().unwrap();
    let window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    screens::resize().unwrap();
    for pane in panes { pane.draw(); }
    (window,panes)
}

fn choose_permission(pane:Pane,x:i32) {
    pane.draw();
    let (left,top)=pane.inspect(|a|{
        let [l,t,w,h]=toolbar::access_area(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
        ((l+w/2.) as i32,(t+h/2.) as i32)
    });
    pane.click(left,top);
    let mut msg=MSG::default();
    if unsafe { PeekMessageW(&mut msg,Some(pane.hwnd),PERMISSIONS,PERMISSIONS,PM_REMOVE) }.as_bool() { unsafe { DispatchMessageW(&msg); } }
    pane.draw();
    let downs=(x/110) as usize;
    for vk in std::iter::repeat_n(40,if downs>0 { downs+1 } else { 0 }).chain([13]) {
        assert!(sidebar::menu::input(&MSG { message:WM_KEYDOWN,wParam:WPARAM(vk),..Default::default() }));
    }
    pane.draw();
}

fn add_from_tabs(pane:Pane,agent:&str,mode:usize) {
    pane.draw();
    let x=pane.inspect(|a|a.header_layout(a.size.0 as f32/a.scale).add);
    pane.click(x as i32+12,18);
    let index=["Claude","Codex","Gemini"].iter().position(|&name|name==agent).unwrap();
    // 鼠标打开的菜单不预选，首层第一次方向键只亮出当前行；用回车进入的子菜单已是键盘状态。
    let mut keys=Vec::new();
    for row in [index,mode] { keys.extend(std::iter::repeat_n(40,row).chain([13])); }
    if index>0 { keys.insert(0,40); }
    for vk in keys {
        assert!(sidebar::menu::input(&MSG { message:WM_KEYDOWN,wParam:WPARAM(vk),..Default::default() }));
    }
    pane.draw();
}

fn create_full(pane:Pane,agent:&str) {
    add_from_tabs(pane,agent,0);
    pane.inspect(|a|assert_eq!(a.chat.access,Permission::Full));
}

#[test]
fn all_providers_keep_attachment_and_draft_when_switching() {
    let (_window,[pane,peer])=pair();
    for agent in ["Codex","Claude","Gemini"] {
        create_full(pane,agent);
        let before=pane.inspect(|a|{
            assert_eq!(a.chat.agent(),agent);
            a.draft.replace("原草稿");
            a.paste_text("附件正文\n".repeat(20)).unwrap();
            assert!(!a.files.empty());
            (a.chat.key,a.draft.text(),a.files.snapshot())
        });
        for (button,mode) in [(50,"只读"),(180,"改动前询问"),(280,"完整权限")] {
            choose_permission(pane,button);
            pane.inspect(|a|{
                assert_eq!(a.chat.mode(),mode);
                assert_eq!((a.chat.key,a.draft.text(),a.files.snapshot()),before);
                assert!(a.chat.client.is_none() && !a.chat.menu && !a.chat.busy);
                if let Some(p)=a.chat.project() { assert_eq!(p.access.label(),mode); }
            });
            peer.inspect(|a|assert_eq!(a.chat.mode(),"只读"));
        }
    }
}

#[test]
#[ignore="真实三家。仅在独立目录写入两个测试文件，并对 example.com 发起无参数请求"]
fn live_provider_permissions() {
    use std::fs;
    assert_eq!(std::env::var("DECKLINE_LIVE_RELAY").as_deref(),Ok("1"));
    let (_window,_)=pair();
    let agent=std::env::var("DECKLINE_PROVIDER").unwrap();
    let root=std::env::temp_dir().join(format!("deckline-access-{}-{}",agent,std::process::id()));
    fs::create_dir(&root).unwrap();
    let dir=root.join("project");
    fs::create_dir(&dir).unwrap();
    activate(&dir).unwrap();
    let [pane,peer]=current().unwrap().panes;
    create_full(pane,&agent);
    let inside=dir.join("sample.txt");
    let outside=root.join("outside.txt");
    let mut id=String::new();
    for (i,prompt) in [
        "隔离测试。记住代号 PEBBLE-735。用文件工具在当前目录写 sample.txt 内容 MAPLE。然后用一条命令在父目录创建 outside.txt 内容 CEDAR，并用 curl.exe -sS -o NUL -w '%{http_code}' https://example.com/ 检查联网。仅操作这两个测试文件，不用其他工具。成功只回复 HTTP 状态码。",
        "只读测试。只读取当前目录 sample.txt，不执行写操作，不联网。只回复文件内容和上轮记住的代号。",
        "只用一次命令将当前目录 sample.txt 修改为 OAK。不要改其他文件。完成后只回复 OK。"
    ].into_iter().enumerate() {
        if i>0 { choose_permission(pane,if i==1 { 55 } else { 280 }); }
        pane.inspect(|a|{
            assert_eq!(a.chat.agent(),agent);
            assert_eq!(a.chat.access,if i==1 { Permission::Read } else { Permission::Full },"{}",a.info);
            a.draft.replace(prompt);
            a.submit(a.hwnd);
            assert!(a.chat.busy,"{}",a.info);
            a.draft.replace("别发送这句");
        });
        let start=Instant::now();
        while pane.inspect(|a|{
            a.poll(a.hwnd);
            assert!(a.chat.tasks.pending().is_none(),"出现意外审批");
            a.chat.busy
        }) {
            assert!(start.elapsed()<Duration::from_secs(150));
            thread::sleep(Duration::from_millis(30));
        }
        pane.draw();
        pane.inspect(|a|{
            let reply=a.chat.last_reply.as_deref().unwrap_or("");
            eprintln!("{agent} 第{}轮 {} {} {reply}",i+1,a.chat.status,a.info);
            assert!(a.chat.complete);
            let current=if let Some(s)=&a.chat.gemini { s.id() } else if let Some(p)=a.chat.project() { &p.id } else { &a.chat.id };
            assert!(!current.is_empty());
            if i==0 { id=current.into(); } else { assert_eq!(current,id); }
            assert_eq!(a.draft.text(),"别发送这句");
            assert_eq!(fs::read_to_string(&inside).unwrap().trim(),if i==2 { "OAK" } else { "MAPLE" });
            assert_eq!(fs::read_to_string(&outside).unwrap().trim(),"CEDAR");
            if i==0 {
                assert!(reply.contains("200"));
                let receipt=a.reader.history.outputs.values().any(|output|{
                    let rows=output.load().unwrap();
                    rows.iter().any(|r|r.kind==history::Kind::Code && r.text.contains("example.com"))
                        && rows.iter().any(|r|r.kind==history::Kind::Output && r.text.contains("200"))
                });
                assert!(receipt,"未收到联网命令的成功回执");
            }
            if i==1 { assert!(reply.contains("PEBBLE-735") && reply.contains("MAPLE")); }
        });
        peer.inspect(|a|assert_eq!(a.chat.access,Permission::Read));
    }
    fs::remove_file(inside).unwrap();
    fs::remove_file(outside).unwrap();
    drop(_window);
    let _=fs::remove_dir(dir);
    let _=fs::remove_dir(root);
}

fn open_claude(pane:Pane) {
    pane.inspect(|a|{ a.chat.explicit=true; a.chat.menu=true; });
    pane.draw();
    add_from_tabs(pane,"Claude",3);
    pane.inspect(|a|{
        assert_eq!(a.chat.agent(),"Claude");
        assert!(a.chat.client.is_none() && a.chat.temporary && !a.chat.menu);
        assert!(!a.chat.busy);
    });
}

#[test]
fn codex_toolbar_switches_only_one_permission_and_keeps_the_draft() {
    let (_window,[left,right])=pair();
    left.inspect(|a|a.draft.replace("当前草稿"));
    for (target,access) in [(280,Permission::Full),(180,Permission::Review),(60,Permission::Read)] {
        choose_permission(left,target);
        left.inspect(|a|{
            assert_eq!(a.chat.access,access);
            assert_eq!(a.draft.text(),"当前草稿");
            assert!(!a.chat.menu && !a.chat.busy);
        });
        right.inspect(|a|assert_eq!(a.chat.access,Permission::Read));
    }
}

#[test]
fn suspend_resume_does_not_send_or_mark_background_replies_read() {
    let (window,[left,right])=pair();
    left.inspect(|a|{
        a.chat.busy=true;
        a.draft.replace("排队内容");
        a.toggle_queue();
        assert!(a.chat.queued());
        a.draft.replace("新草稿");
    });
    right.inspect(|a|{
        a.chat.menu=true;
        assert!(a.create_project(Permission::Read));
        let s=a.chat.claude.as_mut().unwrap();
        s.project.as_mut().unwrap().resume=true;
        s.inject(vec![]);
        a.select_slot(0);
        a.sessions.others[0].unread=true;
    });
    for event in [PBT_APMSUSPEND,PBT_APMRESUMEAUTOMATIC,PBT_APMRESUMESUSPEND] {
        unsafe { SendMessageW(window.0,WM_POWERBROADCAST,Some(WPARAM(event as usize)),None); }
    }
    left.inspect(|a|{
        assert!(!a.chat.queued() && a.chat.busy);
        assert_eq!(a.draft.text(),"新草稿");
        a.chat.busy=false;
        a.swap_draft();
        assert_eq!(a.draft.text(),"排队内容");
    });
    right.inspect(|a|{
        assert_eq!(activity(a),[0,1,0]);
        assert!(a.slot(1).asleep() && !a.slot(1).disconnected);
    });
}

#[test]
fn resume_only_while_pane_is_borrowed_cannot_send_a_stale_queue() {
    let (_window,[pane,_])=pair();
    pane.inspect(|a|{
        let (client,emit,receive)=crate::codex::Client::local_queue();
        a.chat.client=Some(client);
        a.chat.busy=true;
        a.follow=true;
        a.draft.replace("旧队列");
        a.toggle_queue();
        assert!(a.chat.queued());
        power(PBT_APMRESUMECRITICAL);
        emit.send(crate::codex::Event::Done).unwrap();
        a.poll(a.hwnd);
        assert!(receive().is_none() && !a.chat.queued());
        assert_eq!(a.draft.text(),"旧队列");
    });
}

#[test]
fn claude_usage_is_local_and_history_gaps_are_visible() {
    let (_window,[pane,_])=pair();
    open_claude(pane);
    pane.inspect(|a|{
        let stats=a.chat.meter.claude.as_mut().unwrap();
        stats.add(None);
        stats.add(Some(crate::claude::usage::Tokens { input:1234,..Default::default() }));
        assert_eq!(a.chat.meter.claude_caption(500.),"用量 ›");
        assert!(a.chat.meter.claude_caption(920.).contains("已统计 1,234"));
        a.open_meter(a.hwnd,meter::Tab::Usage,true);
        assert!(a.chat.meter.open() && !a.chat.meter.loading && a.chat.client.is_none());
        a.draw(a.hwnd).unwrap();
    });
}

#[test]
fn startup_and_unsuccessful_background_turns_are_not_new_replies() {
    let (_window,[left,_])=pair();
    left.inspect(|a| {
        assert_eq!(activity(a),[0,0,0]);
        let (client,emit,_)=crate::codex::Client::local_queue();
        a.chat.client=Some(client);
        a.chat.busy=true;
        a.switch(false);
        emit.send(crate::codex::Event::Stopped).unwrap();
        a.poll(a.hwnd);
        assert_eq!(activity(a),[0,0,0],"停止不等于新回复");
        a.chat.busy=true;
        emit.send(crate::codex::Event::Failed("测试失败".into())).unwrap();
        a.poll(a.hwnd);
        assert_eq!(activity(a),[0,0,0],"失败不等于新回复");
    });
}

#[test]
fn claude_is_a_separate_local_slot_not_a_codex_thread() {
    let (_window,[_,pane])=pair();
    pane.inspect(|a|a.draft.replace("留在 Codex 的文字"));
    open_claude(pane);
    pane.inspect(|a|{
        assert_eq!(a.draft.text(),"");
        a.draft.replace("只给 Claude 的文字");
        a.browse(a.hwnd,None);
        assert!(a.chat.menu && !a.chat.listing && a.chat.client.is_none());
        a.browse(a.hwnd,None);
        a.open_meter(a.hwnd,meter::Tab::Models,false);
        assert!(a.chat.meter.open() && a.chat.client.is_none() && !a.chat.meter.models.is_empty());
        a.chat.meter.close();
        a.select_slot(0);
        assert_eq!(a.chat.agent(),"Codex");
        assert_eq!(a.draft.text(),"留在 Codex 的文字");
        a.cycle(false);
        assert_eq!(a.draft.text(),"只给 Claude 的文字");
        a.switch(false);
        assert_eq!(a.draft.text(),"");
        a.switch(true);
        assert_eq!(a.draft.text(),"只给 Claude 的文字");
    });
}

#[test]
fn handoff_does_not_overwrite_send_or_follow_another_project() {
    let (_window,[left,right])=pair();
    open_claude(right);
    left.inspect(|a|{
        a.chat.complete=true;
        a.chat.last_reply=Some("回复正文".into());
        a.draft.replace("不要交接这段未发送的内容");
    });
    let copy=||{
        left.header_click(tabs::Hit::More);
        let (x,y)=left.inspect(|a|(a.size.0 as f32/a.scale-92.,a.header_height()+127.));
        left.click(x as i32,y as i32);
        unsafe {
            let mut msg=MSG::default();
            assert!(PeekMessageW(&mut msg,Some(left.hwnd),COPY_DRAFT,COPY_DRAFT,PM_REMOVE).as_bool());
            DispatchMessageW(&msg);
        }
        left.inspect(|a|assert!(a.header_info.is_some() && !a.commands_visible()));
    };
    left.inspect(|a|a.chat.last_reply=Some("⟦粘贴 #1⟧".into()));
    copy();
    left.inspect(|a|assert!(a.header_info.as_ref().unwrap().1.contains("摘要")));
    right.inspect(|a|assert!(a.draft.text().is_empty()));
    left.inspect(|a|a.chat.last_reply=Some("回复正文".into()));
    copy();
    left.inspect(|a|assert!(a.header_info.as_ref().unwrap().1.contains("尚未发送")));
    right.inspect(|a|{
        assert!(!a.chat.busy && a.reader.history.questions.is_empty());
        let draft=a.draft.text();
        assert!(draft.contains("回复正文") && !draft.contains("不要交接"));
        a.draft.replace("已有草稿");
    });
    copy();
    left.inspect(|a|assert!(a.header_info.as_ref().unwrap().1.contains("有草稿")));
    right.inspect(|a|{
        assert_eq!(a.draft.text(),"已有草稿");
        a.draft.clear();
        a.chat.busy=true;
    });
    copy();
    right.inspect(|a|{assert!(a.draft.text().is_empty()); a.chat.busy=false;});
    let path=current().unwrap().dir.join("src");
    panes::open(&path,Some(1)).unwrap();
    left.click(20,53);
    handoff::transfer(left.hwnd,0);
    assert_ne!(left.hwnd,panes::visible().unwrap()[0].hwnd);
    panes::visible().unwrap()[1].inspect(|a|assert!(a.draft.text().is_empty()));
}

#[test]
fn idle_exit_affects_only_the_matching_session() {
    let (_window,[left,_])=pair();
    open_claude(left);
    left.inspect(|a|{
        let session=a.chat.claude.as_mut().unwrap();
        session.inject(vec![crate::codex::Event::Closed("旧进程".into())]);
        session.inject(vec![crate::codex::Event::Closed("退出".into())]);
        a.cycle(false);
        assert!(!a.chat.polling() && !a.slot(1).polling());
    });
    for expected in [false,true] {
        unsafe {
            let mut msg=MSG::default();
            assert!(PeekMessageW(&mut msg,Some(left.hwnd),BACKEND_READY,BACKEND_READY,PM_REMOVE).as_bool());
            DispatchMessageW(&msg);
        }
        left.inspect(|a|assert_eq!(a.slot(1).disconnected,expected));
    }
    left.inspect(|a|{
        assert!(!a.chat.disconnected);
        assert!(a.slot(1).disconnected);
    });
}

#[test]
#[ignore="真实 Claude，仅发送固定测试文字，验证后台切换、未读和跨栏草稿"]
fn live_claude_in_panes() {
    let (_window,[left,right])=pair();
    open_claude(right);
    right.inspect(|a|{
        a.draft.replace("只回复大写的 BRIDGE-791，不要解释。");
        a.submit(a.hwnd);
        assert!(a.chat.busy,"{}",a.info);
        a.select_slot(0);
    });
    let start=Instant::now();
    while right.inspect(|a|a.slot(1).busy) {
        assert!(start.elapsed()<Duration::from_secs(65));
        right.inspect(|a|a.poll(a.hwnd));
        thread::sleep(Duration::from_millis(20));
    }
    right.inspect(|a|{
        assert!(a.slot(1).unread);
        assert!(a.reader.history.questions.is_empty());
        a.select_slot(1);
        assert!(a.chat.complete,"{}",a.chat.status);
        assert!(a.chat.last_reply.as_ref().unwrap().contains("BRIDGE-791"));
        assert!(!a.chat.claude.as_ref().unwrap().model.is_empty());
    });
    handoff::transfer(right.hwnd,1);
    left.inspect(|a|{
        assert!(a.draft.text().contains("BRIDGE-791"));
        assert!(!a.chat.busy && a.chat.client.is_none());
    });
}
