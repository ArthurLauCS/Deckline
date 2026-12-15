use super::*;
use super::super::tests::TestWindow;
use std::time::Duration;

#[test]
fn unlinked_history_preserves_drafts_without_resuming_external_ids() {
    let (window,[left,right])=setup();
    left.inspect(|a|{ a.draft.replace("左栏草稿"); });
    right.inspect(|a|{
        a.init_gemini(crate::gemini::Session::direct());
        a.draft.replace("右栏草稿");
    });
    let data=snapshot().unwrap().replace(r#""transport":"acp","#,"").replace(r#""turns":[]"#,r#""turns":[["原问题","历史回复",[]]]"#);
    drop(window);
    let (_next,[left,right])=setup();
    restore(&Json::parse(&data).unwrap()).unwrap();
    left.inspect(|a|assert_eq!(a.draft.text(),"左栏草稿"));
    right.inspect(|a|{
        assert_eq!(a.draft.text(),"右栏草稿");
        assert!(a.chat.gemini.as_ref().unwrap().id().is_empty() && !a.chat.busy);
        assert!(a.reader.history.rows.iter().any(|r|r.text=="历史回复"));
    });
}

#[test]
fn reboot_preserves_customized_tabs_without_adding_defaults() {
    let (window,[left,right])=setup();
    for pane in [left,right] { pane.inspect(|a|a.preset()); }
    left.inspect(|a|{
        a.draft.replace("第一条草稿");
        a.select_slot(1);
        a.draft.replace("第二条草稿");
        a.chat.marks.name="主会话".into();
    });
    right.inspect(|a|a.add_agent("Claude",sessions::Mode::Confirm));
    let data=snapshot().unwrap();
    drop(window);
    let (_next,[left,right])=setup();
    restore(&Json::parse(&data).unwrap()).unwrap();
    left.inspect(|a|{
        assert_eq!(a.sessions.others.len(),1);
        assert_eq!(a.slot(0).agent(),"Claude");
        assert_eq!(a.chat.agent(),"Codex");
        assert_eq!(a.chat.marks.name,"主会话");
        assert_eq!(a.draft.text(),"第二条草稿");
        a.select_slot(0);
        assert_eq!(a.draft.text(),"第一条草稿");
        assert!(!a.chat.claude.as_ref().unwrap().started());
    });
    right.inspect(|a|{
        assert_eq!(a.slot(0).agent(),"Gemini");
        assert_eq!(a.chat.agent(),"Claude");
        assert_eq!(a.chat.access,Permission::Review);
    });
}

#[test]
fn full_draft_never_sends_or_overwrites_the_previous_draft() {
    let (_window,[left,_])=setup();
    left.inspect(|a|a.draft.replace("保留原文"));
    assert_eq!(full_draft("继续上次工作"),Some(0));
    left.inspect(|a|{
        assert_eq!(a.slot(0).draft,"保留原文");
        assert_eq!(a.slot(0).access,Permission::Read);
        assert_eq!(a.chat.access,Permission::Full);
        assert_eq!(a.draft.text(),"继续上次工作");
        assert!(a.chat.client.is_none() && !a.chat.busy);
    });
}

#[test]
fn encrypted_restore_preserves_each_providers_explicit_choice_and_attachments() {
    let saved={
        let (_window,[left,_])=setup();
        let store=TestStore::install();
        left.inspect(|a|{
            a.chat.explicit=true;
            assert!(a.create_project(Permission::Full));
            a.draft.replace("Claude 草稿");
            a.paste_text("文本附件\n".repeat(10)).unwrap();
            assert!(a.create_slot());
            a.init_gemini(crate::gemini::Session::with_access(crate::gemini::Access::Full));
            a.draft.replace("Gemini 草稿");
            assert!(a.create_slot());
            a.full_thread();
            a.draft.replace("Codex 草稿");
        });
        store.overwrite();
        store.read()
    };
    let (_window,[left,right])=setup();
    restore(&saved).unwrap();
    left.inspect(|a|{
        assert_eq!(a.slot(0).mode(),"只读");
        for (index,agent) in [(1,"Claude"),(2,"Gemini"),(3,"Codex")] {
            a.select_slot(index);
            assert_eq!(a.chat.agent(),agent);
            assert_eq!(a.chat.mode(),"完整权限");
            assert!(a.draft.text().starts_with(&format!("{agent} 草稿")));
            assert_eq!(a.files.empty(),index!=1);
            assert!(!a.chat.busy && a.chat.client.is_none());
        }
        assert!(a.create_slot());
        assert_eq!(a.chat.mode(),"只读");
    });
    right.inspect(|a|assert_eq!(a.chat.mode(),"只读"));
}

#[test]
fn only_the_explicit_full_access_slot_resumes_with_full_access() {
    let saved={
        let (_window,[left,_])=setup();
        let store=TestStore::install();
        left.inspect(|a|{
            a.chat.explicit=true;
            assert!(a.create_slot());
            a.full_thread();
            a.chat.id="full-only".into();
            a.draft.replace("尚未发送");
        });
        store.overwrite();
        store.read()
    };
    let (_window,[left,_])=setup();
    restore(&saved).unwrap();
    left.inspect(|a|{
        assert_eq!(a.slot(0).access,Permission::Read);
        assert_eq!(a.chat.access,Permission::Full);
        assert_eq!(a.chat.id,"full-only");
        assert_eq!(a.draft.text(),"尚未发送");
        assert!(a.chat.client.is_none() && !a.chat.busy);
    });
}

#[test]
fn visible_numbers_survive_a_gap_and_restart() {
    let saved={
        let (_window,[left,_])=setup();
        let store=TestStore::install();
        left.inspect(|a|{
            a.chat.explicit=true;
            for _ in 0..3 { assert!(a.create_slot()); a.chat.explicit=true; }
            a.select_slot(2);
            // 单击关闭第 2 条和最后一条，保留 #1 和 #3。
            for n in [3,1] {
                a.chat.menu=true;
                let y=HEADER+48.+42.*n as f32+15.;
                let x=a.size.0 as f32/a.scale-40.;
                a.pick_session(a.hwnd,x,y,900.);
            }
            assert_eq!(a.sessions.others.len(),1);
            assert_eq!(a.slot(1).number,3);
        });
        store.overwrite();
        store.read()
    };
    let (_window,[left,_])=setup();
    restore(&saved).unwrap();
    left.inspect(|a|{
        assert_eq!((a.slot(0).number,a.slot(1).number),(1,3));
        assert!(a.create_slot());
        assert_eq!(a.chat.number,5);
    });
}

#[test]
fn autosave_waits_for_a_pause_and_cannot_be_postponed_forever() {
    let t=Instant::now();
    let ms=Duration::from_millis;
    assert!(!due(t,t+ms(700),t+ms(2000)));
    assert!(due(t,t+ms(700),t+ms(2200)));
    assert!(due(t,t+ms(9950),t+ms(10000)));
}

#[test]
#[ignore="独立压力检查，48 条模拟会话，持续切换、滚动并保存到独立加密文件"]
fn many_chats_soak() {
    let (_window,_)=setup();
    let root=current().unwrap().dir.clone();
    let paths=["src","src/bin","src/view","assets","installer","src/bin/deckline-workbench","src/bin/deckline-workbench/window","src/bin/deckline-workbench/window/workspace"];
    for dir in paths {
        activate(&root.join(dir)).unwrap();
        for pane in current().unwrap().panes {
            pane.inspect(|a|for n in 0..3 {
                if n>0 { assert!(a.create_slot()); }
                a.reader=Reader::new(History::demo(80));
                a.draft.replace(&format!("{}-{}-{n}",dir,a.side));
                a.reader.tail();
            });
            pane.draw();
        }
    }
    let path=file();
    let (mut store,_)=Store::load(path.clone()).unwrap();
    let mut samples=Vec::new();
    let mut peak=0;
    let mut n=0;
    let start=Instant::now();
    let seconds=std::env::var("DECKLINE_SOAK_SECONDS").ok().and_then(|s|s.parse().ok()).unwrap_or(120);
    while start.elapsed().as_secs()<seconds {
        let t=Instant::now();
        let dir=paths[n%8];
        activate(&root.join(dir)).unwrap();
        for pane in current().unwrap().panes {
            pane.inspect(|a|{
                a.select_slot(n%3);
                assert_eq!(a.draft.text(),format!("{}-{}-{}",dir,a.side,n%3));
                a.reader.scroll(-158.);
                a.draw(a.hwnd).unwrap();
            });
        }
        samples.push(t.elapsed().as_micros());
        if n%32==0 {
            store.save(&snapshot().unwrap()).unwrap();
            let bytes=resources::Processes::app().bytes/1024;
            peak=peak.max(bytes);
            if n%256==0 { eprintln!("step {n}, private KiB {bytes}"); }
        }
        n+=1;
        std::thread::sleep(Duration::from_millis(75));
    }
    samples.sort_unstable();
    eprintln!("switches={n} p50_us={} p95_us={} peak_KiB={} last_KiB={}",samples[n/2],samples[n*95/100],peak,resources::Processes::app().bytes/1024);
    assert_eq!(Store::load(path.clone()).unwrap().1.unwrap().get("desks").arr().len(),8);
    fs::remove_file(path.with_extension("lock")).unwrap();
    fs::remove_file(path).unwrap();
}

fn setup()->(TestWindow,[Pane;2]) {
    let (frame,panes)=build().unwrap();
    let window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    screens::resize().unwrap();
    (window,panes)
}

fn file()->PathBuf {
    std::env::temp_dir().join(format!("deckline-desk-{}-{}.bin",std::process::id(),next_key()))
}

pub(in crate::window::workspace) struct TestStore(PathBuf);

impl TestStore {
    pub(in crate::window::workspace) fn install()->Self {
        let path=file();
        STORE.set(Some(Store::load(path.clone()).unwrap().0));
        Self(path)
    }

    pub(in crate::window::workspace) fn overwrite(&self) {
        let mut other=Store::load(self.0.clone()).unwrap().0;
        other.save(&snapshot().unwrap()).unwrap();
    }

    pub(in crate::window::workspace) fn read(&self)->Json {
        Store::load(self.0.clone()).unwrap().1.unwrap()
    }
}

impl Drop for TestStore {
    fn drop(&mut self) {
        reset();
        let _=fs::remove_file(self.0.with_extension("lock"));
        let _=fs::remove_file(&self.0);
    }
}

#[test]
fn a_write_started_before_answering_cannot_authorize_the_next_turn() {
    let (_window,[pane,_])=setup();
    let store=TestStore::install();
    pane.inspect(|a|a.draft.replace("原记录"));
    start_write(true).unwrap();
    let needed=next_write();
    pane.inspect(|a|a.draft.replace("已确认"));
    finish_write().unwrap();
    assert!(!answer_saved(needed).unwrap());
    finish_write().unwrap();
    assert!(answer_saved(needed).unwrap());
    let data=store.read();
    let chat=&data.get("desks").arr()[0].get("panes").arr()[0].arr()[0];
    assert_eq!(value(chat.get("draft"),"text"),"已确认");
}

#[test]
fn closing_while_autosave_runs_does_not_lose_last_edits() {
    let (_window,[pane,_])=setup();
    let path=file();
    STORE.set(Some(Store::load(path.clone()).unwrap().0));
    pane.inspect(|a|a.draft.replace("自动保存的旧内容"));
    let now=Instant::now()-Duration::from_secs(4);
    AUTO.with_borrow_mut(|a|a.since=Some((now,now)));
    checkpoint().unwrap();
    pane.inspect(|a|a.draft.replace("关窗前最后的草稿"));
    save().unwrap();
    let j=Store::load(path.clone()).unwrap().1.unwrap();
    let chat=&j.get("desks").arr()[0].get("panes").arr()[0].arr()[0];
    assert_eq!(value(chat.get("draft"),"text"),"关窗前最后的草稿");
    fs::remove_file(path.with_extension("lock")).unwrap();
    fs::remove_file(path).unwrap();
}

#[test]
fn encrypted_file_rejects_damage_and_stale_writers() {
    let path=file();
    let (mut first,_)=Store::load(path.clone()).unwrap();
    let (mut second,_)=Store::load(path.clone()).unwrap();
    let data=r#"{"format":1,"desks":[{"dir":"D:/private-draft"}]}"#;
    first.save(data).unwrap();
    let mut bytes=fs::read(&path).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("private-draft"));
    assert_eq!(Store::load(path.clone()).unwrap().1,Json::parse(data));
    assert_eq!(second.save(data).unwrap_err().kind(),io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&path).unwrap(),bytes);
    let middle=bytes.len()/2;
    bytes[middle]^=128;
    fs::write(&path,bytes).unwrap();
    assert!(Store::load(path.clone()).is_err());
    fs::remove_file(path.with_extension("lock")).unwrap();
    fs::remove_file(path).unwrap();
}

#[test]
fn reboot_restores_selected_pair_and_preserves_marks_and_large_drafts_without_temporary_content() {
    let (window,[left,right])=setup();
    let root=current().unwrap().dir.clone();
    let other=root.join("src");
    let body="大段文字😀".repeat(350);
    left.inspect(|a|{
        a.draft.replace("第一份草稿");
        a.chat.marks.name="保留名".into();
        a.chat.marks.pinned=true;
        assert!(a.create_slot());
        a.paste_text(body.clone()).unwrap();
        a.draft.select(0,2);
        a.chat.marks.archived=true;
        a.slot_mut(0).unread=true;
    });
    right.inspect(|a|{
        assert!(a.new_claude());
        a.chat.marks.name="临时名字".into();
        a.draft.replace("绝不落盘");
    });
    panes::open(&other,Some(1)).unwrap();
    let peer=panes::visible().unwrap()[1];
    peer.inspect(|a|{ assert!(a.create_project(Permission::Review)); a.draft.replace("待核对"); });
    remember(peer.hwnd,peer.draft);
    // 旧版保留左栏时，右栏和侧栏选中的是另一棵树。
    let data=snapshot().unwrap().replacen(&format!(r#""left":{}"#,path(&other)),&format!(r#""left":{}"#,path(&root)),1)
        .replace(r#""pinL":false"#,r#""pinL":true"#);
    assert!(!data.contains("绝不落盘") && !data.contains("临时名字"));
    drop(window);
    let (_next,_)=setup();
    assert_eq!(restore(&Json::parse(&data).unwrap()).unwrap(),1);
    let [other_left,right]=panes::visible().unwrap();
    assert_eq!(other_left.inspect(|a|a.directory.clone()),other);
    let left=DESKS.with_borrow(|ds|ds.iter().find(|d|d.dir==root).unwrap().panes[0]);
    left.inspect(|a|{
        assert_eq!(a.directory,root);
        assert_eq!(a.sessions.active,1);
        assert!(a.chat.marks.archived && !a.chat.unread);
        assert!(a.slot(0).unread && a.slot(0).marks.pinned);
        assert_eq!(a.slot(0).marks.name,"保留名");
        assert_eq!(a.slot(0).draft,"第一份草稿");
        assert_eq!(a.draft.selection(),(0,2));
        assert_eq!(a.files.prepare(&a.draft.text()).unwrap().0.text,body);
        a.draft.select(0,0);
        a.paste_text(body.clone()).unwrap();
        assert_eq!(a.files.prepare(&a.draft.text()).unwrap().0.text,body.repeat(2));
    });
    right.inspect(|a|{
        assert_eq!(a.directory,other);
        assert!(a.chat.access==Permission::Review && !a.chat.asleep() && !a.chat.claude.as_ref().unwrap().started());
        assert_eq!(a.draft.text(),"待核对");
        assert_eq!(activity(a),[0,0,0]);
    });
}

#[test]
fn gemini_power_resume_and_approval_disconnect_restore_only_text_and_drafts() {
    use crate::codex::{Event,Request};
    let (active,ended)={
        let (_window,[pane,_])=setup();
        let store=TestStore::install();
        let (_clicks,send)=pane.inspect(|a|{
            a.init_gemini(crate::gemini::Session::direct());
            let channel=a.chat.gemini.as_mut().unwrap().simulated_turn("检查示例");
            a.chat.busy=true;
            a.reader.begin("检查示例","Gemini");
            a.poll(a.hwnd);
            a.draft.replace("等候中的消息");
            a.toggle_queue();
            assert!(a.chat.queued());
            a.draft.replace("保留新草稿");
            channel
        });
        power(PBT_APMSUSPEND);
        power(PBT_APMRESUMEAUTOMATIC);
        send(Event::Text("收到的片段\n".into()));
        send(Event::Request(Request::local_approval("42","edit",true),Box::default()));
        pane.inspect(|a|{
            a.poll(a.hwnd);
            assert!(!a.chat.queued() && a.chat.has_spare());
            assert_eq!(activity(a),[1,0,0]);
            a.draw(a.hwnd).unwrap();
        });
        store.overwrite();
        let active=store.read();
        send(Event::Failed("连接中断".into()));
        pane.inspect(|a|{
            a.poll(a.hwnd);
            assert_eq!(activity(a),[0,0,0]);
            assert_eq!(a.draft.text(),"保留新草稿");
            assert!(!a.chat.unread && !a.chat.complete && !a.chat.tasks.available());
        });
        store.overwrite();
        (active,store.read())
    };
    for (snapshot,outcome) in [(active,Change::Interrupted),(ended,Change::Failed)] {
        let (_window,[pane,_])=setup();
        restore(&snapshot).unwrap();
        pane.inspect(|a|{
            assert_eq!(a.chat.outcome,Some(outcome));
            assert!(a.chat.native_gemini() && !a.chat.tasks.available());
            assert!(!a.chat.unread && !a.chat.busy && !a.chat.queued() && !a.chat.complete);
            assert!(a.reader.history.rows.iter().any(|r|r.text=="收到的片段"));
            assert_eq!(a.reader.history.questions.len(),1);
            assert_eq!(a.draft.text(),"保留新草稿");
            a.swap_draft();
            assert_eq!(a.draft.text(),"等候中的消息");
            a.draw(a.hwnd).unwrap();
        });
    }
}

#[test]
fn unacknowledged_and_queued_messages_restore_as_manual_drafts_only() {
    let (window,[left,_])=setup();
    let (client,_emit,receive)=crate::codex::Client::local_queue();
    left.inspect(|a|{
        a.chat.client=Some(client);
        a.draft.replace("正在初始化");
        a.submit(a.hwnd);
        assert_eq!(receive().as_deref(),Some("正在初始化"));
        a.draft.replace("等候中");
        a.toggle_queue();
        assert!(a.chat.queued());
        a.draft.replace("新编辑内容");
    });
    let data=snapshot().unwrap();
    drop(window);
    let (_window,[pane,_])=setup();
    restore(&Json::parse(&data).unwrap()).unwrap();
    pane.inspect(|a|{
        assert_eq!(a.draft.text(),"新编辑内容");
        assert_eq!(a.chat.outcome,Some(Change::Interrupted));
        assert!(a.chat.client.is_none() && !a.chat.queued() && !a.chat.busy);
        a.swap_draft();
        assert_eq!(a.draft.text(),"正在初始化");
        a.swap_draft();
        assert_eq!(a.draft.text(),"等候中");
    });
}

#[test]
fn interrupted_first_claude_turn_cannot_silently_change_identity() {
    let (window,[left,_])=setup();
    let id=left.inspect(|a|{
        assert!(a.create_project(Permission::Read));
        a.chat.busy=true;
        a.chat.turn=next_key();
        a.draft.replace("不要丢失");
        a.chat.project().unwrap().id.clone()
    });
    let data=snapshot().unwrap();
    drop(window);
    let (_window,[pane,_])=setup();
    restore(&Json::parse(&data).unwrap()).unwrap();
    pane.draw();
    let end=Instant::now()+Duration::from_secs(3);
    while pane.inspect(|a|{ a.reopened(); a.chat.loading }) {
        assert!(Instant::now()<end);
        std::thread::sleep(Duration::from_millis(10));
    }
    pane.inspect(|a|{
        assert_eq!(a.chat.project().unwrap().id,id);
        assert!(a.chat.disconnected && !a.chat.unread);
        a.submit(a.hwnd);
        assert_eq!(a.draft.text(),"不要丢失");
        assert!(!a.chat.claude.as_ref().unwrap().started());
    });
}

#[test]
fn only_matching_workbench_rollouts_can_reopen() {
    let file=file().with_extension("jsonl");
    let dir=Path::new("C:/example");
    let header=r#"{"type":"session_meta","payload":{"id":"one","cwd":"C:/example","originator":"deckline_workbench"}}"#;
    fs::write(&file,header).unwrap();
    assert!(codex_history(dir,"one",&file).is_none());
    let row=format!("{header}\n{}",r#"{"role":"user","content":"第一轮"}"#);
    fs::write(&file,&row).unwrap();
    assert!(codex_history(dir,"one",&file).is_some());
    assert!(codex_history(dir,"two",&file).is_none());
    assert!(codex_history(Path::new("D:/elsewhere"),"one",&file).is_none());
    fs::write(&file,row.replace("deckline_workbench","other")).unwrap();
    assert!(codex_history(dir,"one",&file).is_none());
    fs::remove_file(file).unwrap();
}

#[test]
fn idle_sleeps_only_inactive_saved_projects_and_keeps_real_unread() {
    let (_window,[pane,_])=setup();
    let now=Instant::now();
    pane.inspect(|a|{
        for _ in 0..3 {
            assert!(a.create_project(Permission::Read));
            let session=a.chat.claude.as_mut().unwrap();
            session.project.as_mut().unwrap().resume=true;
            session.inject(Vec::new());
            a.chat.finished=Some(now);
        }
        a.slot_mut(1).unread=true;
        a.slot_mut(2).busy=true;
    });
    sleep_background(now+Duration::from_secs(899));
    pane.inspect(|a|assert!(!a.slot(1).asleep()));
    sleep_background(now+Duration::from_secs(901));
    pane.inspect(|a|{
        assert!(a.slot(1).asleep() && a.slot(1).unread);
        assert!(!a.slot(2).asleep() && !a.chat.asleep());
        assert_eq!(activity(a),[0,1,1]);
    });
}


#[test]
fn missing_folders_are_skipped_unless_there_is_something_to_recover() {
    let (_window,_)=setup();
    let missing=crate::config::temp_path();
    let dir=path(&missing);
    let data=|s:&str|Json::parse(&format!(r#"{{"desks":[{{"dir":{dir},"panes":[[{s}],[]]}}]}}"#)).unwrap();
    let before=DESKS.with_borrow(Vec::len);
    restore(&data(r#"{"explicit":true}"#)).unwrap();
    assert_eq!(DESKS.with_borrow(Vec::len),before);
    let draft=data(r#"{"draft":{"text":"找回我","files":[]}}"#);
    restore(&draft).unwrap();
    assert_ne!(current().unwrap().dir,missing);
    assert_eq!(DESKS.with_borrow(Vec::len),before+1);
    for row in [r#"{"spare":[{}]}"#,r#"{"reviews":[{"notes":[{}]}]}"#,r#"{"gemini":{"turns":[[]]}}"#,r#"{"waiting":true}"#] {
        assert!(needs_recovery(&data(row).get("desks").arr()[0]));
    }
}
