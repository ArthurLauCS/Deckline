use super::*;
use super::super::tests::TestWindow;
use std::time::Duration;

#[test]
fn legacy_encrypted_desk_replays_receipts_and_interrupted_gemini_without_resending() {
    let (window,_)=setup();
    let dir=path(&current().unwrap().dir);
    let old=r#"{"format":1,"selected":DIR,"desks":[{"dir":DIR,"panes":[[{"current":true,"number":7,"outcome":5,
        "draft":{"text":"旧草稿","files":[]},"gemini":{"transport":"acp","access":"read","turns":[["旧问题","旧回答"],
        ["汇总\n\n〔来自 左栏 的回复〕\n结果","已合并",[]]],"receipts":[[1,true,false,[["左栏",6]]]],
        "notes":[[0,"完成旧轮次"]],"inflight":"未确认操作","partial":"保留片段","operations":[]}}],[]]}]}"#.replace("DIR",&dir);
    let file=TestStore(file());
    fs::write(&file.0,protect(old.as_bytes(),true).unwrap()).unwrap();
    let (mut store,data)=Store::load(file.0.clone()).unwrap();
    drop(window);
    let (_next,[pane,_])=setup();
    restore(&data.unwrap()).unwrap();
    pane.inspect(|a|{
        assert_eq!(a.chat.number,7);
        assert_eq!(a.draft.text(),"旧草稿");
        assert_eq!(a.chat.outcome,Some(Change::Interrupted));
        assert!(!a.chat.busy && !a.chat.queued() && !a.chat.tasks.available());
        let h=&a.reader.history;
        assert_eq!(h.questions.len(),2);
        for text in ["旧回答","完成旧轮次","已回传","已合并","保留片段","未自动重发"] {
            assert!(h.rows.iter().any(|r|r.text.contains(text)),"{text}");
        }
    });
    store.save(&snapshot().unwrap()).unwrap();
    assert!(fs::read(&file.0).unwrap().starts_with(b"DLWB3\0"));
    let saved=file.read();
    let data=saved.get("desks").arr()[0].get("panes").arr()[0].arr()[0].get("gemini");
    assert_eq!(data.get("turns").arr().len(),3);
    assert_eq!(data.get("receipts").arr().len(),1);
    assert_eq!(data.get("inflight").str(),Some(""));
}

// 接回来的旧存档里，同一条会话的轮次标记可能有两份：轮次不同的都留着，同一轮以后来的为准。
#[test]
fn marks_saved_twice_for_one_chat_are_kept_together() {
    let (_window,_)=setup();
    let saved=snapshot().unwrap().replacen(r#""notes":[]"#,r#""notes":[["Codex|t",[[1,0,"第一轮",""],[2,1,"第二轮",""]]],["Codex|t",[[7,1,"第二轮，改过",""],[8,2,"第三轮",""]]]]"#,1);
    assert!(saved.contains("第三轮"));
    restore(&Json::parse(&saved).unwrap()).unwrap();
    assert_eq!(turn_notes("Codex","t").into_iter().collect::<Vec<_>>(),[(0,"第一轮".into()),(1,"第二轮，改过".into()),(2,"第三轮".into())]);
}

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
    for (pane,list) in [(left,&["Claude","Codex"][..]),(right,&["Gemini"][..])] { pane.inspect(|a|a.preset(list,false)); }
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
    // 没存过会话的那一栏垫的是选好的第一家，权限和新会话一样。
    right.inspect(|a|assert_eq!((a.chat.agent(),a.chat.access,a.chat.explicit),("Claude",workspace::new_permission(),false)));
}

#[test]
fn gemini_reopen_checks_both_access_records_before_loading() {
    for (outer,inner,expected) in [(false,"review",None),(true,"read",None),(true,"review",Some(Permission::Review)),(false,"read",Some(Permission::Read))] {
        let (_window,[left,_])=setup();
        left.inspect(|a|{
            let row=format!(r#"{{"review":{outer},"full":false,"gemini":{{"transport":"acp","access":"{inner}","turns":[]}}}}"#);
            let before=a.chat.key;
            let result=reopen_row(a,&row,false);
            if let Some(mode)=expected {
                result.unwrap();
                assert_eq!(a.chat.access,mode);
                assert!(a.chat.gemini.is_some());
            } else {
                assert!(result.is_err(),"{outer} / {inner}");
                assert_eq!(before,a.chat.key);
                assert!(a.chat.gemini.is_none());
            }
        });
    }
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
            // 单击关闭第 2 条和最后一条，保留 #1 和 #4。#2 是另一栏的。
            for n in [3,1] {
                a.chat.menu=true;
                let y=HEADER+48.+42.*n as f32+15.;
                let x=a.size.0 as f32/a.scale-40.;
                a.pick_session(a.hwnd,x,y,900.);
            }
            assert_eq!(a.sessions.others.len(),1);
            assert_eq!(a.slot(1).number,4);
        });
        store.overwrite();
        store.read()
    };
    let (_window,[left,_])=setup();
    restore(&saved).unwrap();
    left.inspect(|a|{
        assert_eq!((a.slot(0).number,a.slot(1).number),(1,4));
        // 用过的编号不再发给新会话。
        assert!(a.create_slot());
        assert_eq!(a.chat.number,6);
    });
}

// 另一栏只垫着一张没用过的空白页，不存档。重启后它的编号要让开装回来的那几条。
#[test]
fn an_unused_pane_never_repeats_a_restored_number() {
    let (_window,[left,right])=setup();
    let dir=path(&current().unwrap().dir);
    let row=|n:u32,text:&str|format!(r#"{{"number":{n},"current":{},"draft":{{"text":"{text}","files":[]}}}}"#,n==2);
    restore(&Json::parse(&format!(r#"{{"format":2,"selected":{dir},"desks":[{{"dir":{dir},"side":0,"panes":[[{},{}],[]]}}]}}"#,row(1,"甲"),row(2,"乙"))).unwrap()).unwrap();
    let mut numbers=left.inspect(|a|(0..=a.sessions.others.len()).map(|i|a.slot(i).number).collect::<Vec<_>>());
    numbers.sort_unstable();
    assert_eq!(numbers,[1,2]);
    assert!(!numbers.contains(&right.inspect(|a|a.chat.number)));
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
                if n<=a.sessions.others.len() { a.select_slot(n); } else { assert!(a.create_slot()); }
                assert_eq!(a.sessions.active,n);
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
    let _=fs::remove_file(path.with_extension("bak"));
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
        let _=fs::remove_file(self.0.with_extension("bak"));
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
fn stage4_btw_only_input_arms_autosave_and_survives_restart() {
    let saved={
        let (window,[left,_])=setup();
        let store=TestStore::install();
        let edit=left.inspect(|a|{
            a.open_btw_panel(None,false);
            a.draw(a.hwnd).unwrap();
            a.btw_edit.hwnd
        });
        AUTO.with_borrow_mut(|a|{a.window=window.0;a.since=None;});
        // 多行 EDIT 的 WM_SETTEXT 不产生 EN_CHANGE，按用户实际插入文字的路径测试。
        unsafe { SendMessageW(edit,0xc2,Some(WPARAM(1)),Some(LPARAM(w!("未发的旁聊").as_ptr() as isize))); }
        assert!(AUTO.with_borrow(|a|a.since.is_some()),"单独输入顺便问未安排保存");
        let now=Instant::now()-Duration::from_secs(4);
        AUTO.with_borrow_mut(|a|a.since=Some((now,now)));
        checkpoint().unwrap();
        finish_write().unwrap();
        store.read()
    };
    let (_window,[left,_])=setup();
    restore(&saved).unwrap();
    left.inspect(|a|{
        assert_eq!(a.chat.btw_draft,"未发的旁聊");
        assert!(a.draft.text().is_empty() && !a.chat.busy);
    });
}

#[test]
fn stage4_btw_draft_alone_keeps_a_blank_read_only_tab_in_snapshot() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        a.chat.access=Permission::Read;
        a.chat.explicit=false;
        a.open_btw_panel(None,false);
        a.draw(a.hwnd).unwrap();
        a.btw_edit.replace("只写在抽屉");
        a.close_drawer();
        assert!(a.has_unsent(&a.chat));
    });
    assert!(snapshot().unwrap().contains("只写在抽屉"));
}

#[test]
fn deep_completed_turn_is_saved_on_next_tick_even_when_typing_continues() {
    let (window,[pane,_])=setup();
    let store=TestStore::install();
    AUTO.with_borrow_mut(|a|a.window=window.0);
    pane.inspect(|a|a.draft.replace("旧内容"));
    start_write(true).unwrap();
    completed();
    pane.inspect(|a|a.draft.replace("新内容"));
    changed();
    finish_write().unwrap();
    checkpoint().unwrap();
    finish_write().unwrap();
    let data=store.read();
    let chat=&data.get("desks").arr()[0].get("panes").arr()[0].arr()[0];
    assert_eq!(value(chat.get("draft"),"text"),"新内容");
    pane.inspect(|a|a.draft.replace("未停笔"));
    changed();
    checkpoint().unwrap();
    assert!(AUTO.with_borrow(|a|a.task.is_none()),"普通输入仍需等待停笔");
}

#[test]
fn stage4_idle_notification_does_not_reencrypt_an_unchanged_workspace() {
    let (_window,[pane,_])=setup();
    let _store=TestStore::install();
    pane.inspect(|a|a.draft.replace("没有新输入"));
    start_write(false).unwrap();
    finish_write().unwrap();
    // 每次加密的结果都不同，文件逐字节相同就说明没有重写。
    let disk=||fs::read(STORE.with_borrow(|s|s.as_ref().unwrap().file.clone())).unwrap();
    let old=disk();
    start_write(false).unwrap();
    finish_write().unwrap();
    assert!(disk()==old,"没有新内容时不应重写整个现场");
    pane.inspect(|a|a.draft.replace("有新输入"));
    start_write(false).unwrap();
    finish_write().unwrap();
    assert!(disk()!=old);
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
    let _=fs::remove_file(path.with_extension("bak"));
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
    let _=fs::remove_file(path.with_extension("bak"));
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
        send(Event::Request(Request::local_approval("42","edit",true),Default::default()));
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
fn reopen_before_running_keeps_inflight_out_of_composer() {
    let (_window,[pane,_])=setup();
    let (client,_events,receive)=crate::codex::Client::local_queue();
    pane.inspect(|a|{
        a.chat.client=Some(client);
        a.draft.replace("in flight");
        a.submit(a.hwnd);
        assert!(receive().is_some());
        let row=capture(a,&a.chat,true,&mut [1024;2],&mut 1024).unwrap();
        let row=Json::parse(&row).unwrap();
        assert_eq!(value(row.get("draft"),"text"),"");
        assert_eq!(value(row.get("unsent"),"text"),"in flight");
    });
}

#[test]
fn reopen_subscribed_turn_never_replaces_new_typing_or_resends() {
    for running in [false,true] {
        for draft in ["","next draft"] {
            let (window,[pane,_])=setup();
            let (client,emit,receive)=crate::codex::Client::local_queue();
            let row=pane.inspect(|a|{
                a.chat.client=Some(client);
                a.draft.replace("already sent");
                a.submit(a.hwnd);
                assert!(receive().is_some());
                if running { emit.send(crate::codex::Event::Running).unwrap(); a.poll(a.hwnd); }
                a.draft.replace(draft);
                capture(a,&a.chat,true,&mut [1024;2],&mut 1024).unwrap()
                    .replace(r#""subscription":null"#,r#""subscription":{"host":"test","session":8,"turn":9}"#)
            });
            drop(window);
            let (_reopened,[pane,_])=setup();
            pane.inspect(|a|{
                install(a,&[Json::parse(&row).unwrap()]).unwrap();
                assert_eq!(a.draft.text(),draft);
                assert_eq!(a.chat.unsent.is_some(),!running);
                assert!(!a.chat.has_spare());
            });
        }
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
        assert_eq!(receive().as_deref().map(crate::dispatch::original),Some("正在初始化"));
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
        assert!(!a.chat.disconnected && !a.chat.unread && !a.chat.cold);
        assert!(a.chat.project().unwrap().resume && !a.chat.busy);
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
    assert!(codex_history(dir,"one",&file,Default::default()).is_none());
    let row=format!("{header}\n{}",r#"{"role":"user","content":"第一轮"}"#);
    fs::write(&file,&row).unwrap();
    assert!(codex_history(dir,"one",&file,Default::default()).is_some());
    assert!(codex_history(dir,"two",&file,Default::default()).is_none());
    assert!(codex_history(Path::new("D:/elsewhere"),"one",&file,Default::default()).is_none());
    fs::write(&file,row.replace("deckline_workbench","other")).unwrap();
    assert!(codex_history(dir,"one",&file,Default::default()).is_none());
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

#[test]
fn general_slot_restores_its_own_tabs_and_drafts_apart_from_the_main_tree() {
    let (window,[left,_])=setup();
    let root=current().unwrap().dir.clone();
    let general=crate::projects::general(&root);
    left.inspect(|a|{ a.preset(&["Claude","Codex"],false); a.draft.replace("主草稿"); a.chat.marks.name="主会话".into(); });
    panes::open(&general,Some(0)).unwrap();
    let [g_left,g_right]=panes::visible().unwrap();
    assert_ne!(g_left.hwnd,left.hwnd);
    let first=g_left.inspect(|a|{
        assert_eq!(a.directory,root);
        assert_eq!(a.draft.text(),"");
        a.draft.replace("通用草稿");
        a.chat.marks.name="通用会话".into();
        let first=a.sessions.active;
        assert!(a.create_slot());
        a.draft.replace("通用第二条");
        first
    });
    g_right.inspect(|a|a.draft.replace("通用右栏"));
    remember(g_left.hwnd,g_left.draft);
    let data=snapshot().unwrap();
    assert!(!general.exists());
    drop(window);
    let (_next,_)=setup();
    restore(&Json::parse(&data).unwrap()).unwrap();
    // 重启后仍停在通用对话，主工作树的会话与草稿各归各位。
    assert_eq!(key(&current().unwrap().dir),key(&general));
    let find=|dir:&Path|DESKS.with_borrow(|ds|ds.iter().find(|d|key(&d.dir)==key(dir)).cloned().unwrap());
    let (g,m)=(find(&general),find(&root));
    assert!(!Rc::ptr_eq(&g,&m));
    g.panes[0].inspect(|a|{
        assert_eq!(a.directory,root);
        assert_ne!(a.sessions.active,first);
        assert_eq!(a.draft.text(),"通用第二条");
        assert_eq!(a.slot(first).marks.name,"通用会话");
        assert_eq!(a.slot(first).draft,"通用草稿");
    });
    g.panes[1].inspect(|a|assert_eq!(a.draft.text(),"通用右栏"));
    m.panes[0].inspect(|a|{
        assert_eq!(a.directory,root);
        assert_eq!(a.chat.marks.name,"主会话");
        assert_eq!(a.draft.text(),"主草稿");
        assert!((0..=a.sessions.others.len()).all(|i|a.slot(i).marks.name!="通用会话"));
    });
}

// 通用对话与主工作树共用实际目录，但 Codex/Claude 历史列表、关闭后的命名与归档按工作区身份各归各的，重启后仍分开；
// 后台接回记录写实际目录和身份两项，只接回到身份对应的那组窗口。
#[test]
fn general_slot_history_names_and_owners_stay_apart_and_survive_restart() {
    use crate::codex::{Client,Entry,Event};
    let (window,[left,_])=setup();
    let root=current().unwrap().dir.clone();
    let general=crate::projects::general(&root);
    panes::open(&general,Some(0)).unwrap();
    let [g_left,_]=panes::visible().unwrap();
    // 通用对话里发出的 Codex 会话和 Claude 会话都登记归通用对话。
    let (client,emit,_)=Client::local_queue();
    g_left.inspect(|a|{ assert_eq!(a.space,general); a.chat.claude=None; a.chat.gemini=None; a.chat.client=Some(client); a.chat.busy=true; });
    emit.send(Event::Ready { model:"m".into(),effort:"high".into(),id:"t-general".into(),path:Default::default() }).unwrap();
    g_left.inspect(|a|{ a.poll(a.hwnd); assert_eq!(a.chat.id,"t-general"); a.chat.busy=false; });
    restore::claim(&general,"Claude","c-general");
    // 主工作树不登记，旧会话默认归主工作树。
    restore::claim(&root,"Codex","t-main");
    for (agent,id,main,side) in [("Codex","t-general",false,true),("Claude","c-general",false,true),("Codex","t-main",true,false),("Claude","c-old",true,false)] {
        assert_eq!(restore::owns(&root,agent,id),main,"{agent} {id}");
        assert_eq!(restore::owns(&general,agent,id),side,"{agent} {id}");
    }
    // 同一份按目录列出的 Codex 历史：两个槽位各自只看到自己的会话。
    let rows=||["t-general","t-main"].map(|id|Entry { id:id.into(),title:id.into(),updated:1,path:Default::default(),model:String::new(),effort:String::new() }).to_vec();
    let listed=|pane:Pane|{
        let (client,emit,_)=Client::local_queue();
        pane.inspect(|a|{ a.chat.claude=None; a.chat.gemini=None; a.chat.client=Some(client); a.chat.id.clear(); a.chat.menu=true; a.chat.listing=true; });
        emit.send(Event::Listed(rows())).unwrap();
        pane.inspect(|a|{ a.poll(a.hwnd); a.chat.entries.iter().map(|e|e.id.clone()).collect::<Vec<_>>() })
    };
    assert_eq!(listed(g_left),["t-general"]);
    assert_eq!(listed(left),["t-main"]);
    // 关闭后的命名、归档按身份记，另一个槽位看不到。
    g_left.inspect(|a|{
        a.chat.id="t-general".into();
        a.chat.marks.name="通用命名".into();
        a.chat.marks.archived=true;
        restore::remember_closed(&a.space,&a.chat);
    });
    assert_eq!(restore::marks(&general,"Codex","t-general").name,"通用命名");
    assert!(restore::marks(&root,"Codex","t-general").name.is_empty());
    assert_eq!(restore::title(&root,"Codex","t-general","原标题"),"原标题");
    // 后台接回记录：身份找到通用对话这组窗口，实际目录必须是它的主仓库根；旧格式按目录找主工作树。
    let parked=|dir:&Path,space:Option<&Path>|{
        let space=space.map_or(String::new(),|s|format!(r#","space":{}"#,crate::json::quote(&key(s))));
        Json::parse(&format!(r#"{{"dir":{}{space}}}"#,crate::json::quote(&key(dir)))).unwrap()
    };
    let desk=|v:&Json|relay::desk_of(v).map(|d|key(&d.dir));
    assert_eq!(desk(&parked(&root,Some(&general))),Some(key(&general)));
    assert_eq!(desk(&parked(&root,Some(&root))),Some(key(&root)));
    assert_eq!(desk(&parked(&root,None)),Some(key(&root)));
    assert_eq!(desk(&parked(&general,Some(&general))),None,"虚拟路径不能当实际目录");
    assert_eq!(desk(&parked(Path::new("C:/elsewhere"),Some(&general))),None,"实际目录与身份不符");
    // 重启后归属和命名仍分开。
    let data=snapshot().unwrap();
    drop(window);
    let (_next,_)=setup();
    restore(&Json::parse(&data).unwrap()).unwrap();
    assert!(restore::owns(&general,"Codex","t-general") && !restore::owns(&root,"Codex","t-general"));
    assert!(restore::owns(&general,"Claude","c-general") && !restore::owns(&root,"Claude","c-general"));
    assert_eq!(restore::marks(&general,"Codex","t-general").name,"通用命名");
    assert!(restore::marks(&root,"Codex","t-general").name.is_empty());
}

// 早于归属登记的旧快照里，保存在通用对话这组窗口的会话补登记；已有登记不改，主工作树不登记，无证据的不猜。
#[test]
fn old_snapshots_adopt_sessions_saved_in_the_general_slot_without_overriding_claims() {
    let root=std::env::temp_dir().join("deckline-adopt-repo");
    let general=crate::projects::general(&root);
    OWNERS.with_borrow_mut(|m|{ m.clear(); m.insert(session_tag("Codex","t-moved"),key(&root.join("other"))); });
    let desk=|dir:&Path,rows:&str|format!(r#"{{"dir":{},"panes":[[{rows}],[]]}}"#,crate::json::quote(&dir.to_string_lossy()));
    let old=format!(r#"{{"desks":[{},{}]}}"#,
        desk(&general,r#"{"id":"t-old"},{"id":"c-old","claude":true},{"id":"","claude":true},{"id":"t-moved"}"#),
        desk(&root,r#"{"id":"t-main"}"#));
    let j=Json::parse(&old).unwrap();
    for d in j.get("desks").arr() { adopt(d); }
    assert!(owns(&general,"Codex","t-old") && !owns(&root,"Codex","t-old"));
    assert!(owns(&general,"Claude","c-old") && !owns(&root,"Claude","c-old"));
    assert!(owns(&root,"Codex","t-main") && !owns(&general,"Codex","t-main"),"主工作树的会话不登记");
    assert!(!owns(&general,"Codex","t-moved"),"已有登记不被覆盖");
    assert!(owns(&root,"Codex","t-unknown") && !owns(&general,"Codex","t-unknown"),"无证据的旧会话仍归主工作树");
    OWNERS.with_borrow_mut(|m|m.clear());
}

// Gemini 的会话编号在内层存档。补登记按内层编号，外层编号为空或另有值都不作数；已确认的登记不被覆盖。
#[test]
fn gemini_sessions_are_adopted_by_their_inner_archive_id_without_overriding_claims() {
    let root=std::env::temp_dir().join("deckline-adopt-gemini");
    let general=crate::projects::general(&root);
    OWNERS.with_borrow_mut(|m|{ m.clear(); m.insert(session_tag("Gemini","g-claimed"),key(&root)); });
    let rows=r#"{"id":"","gemini":{"id":"g-inner","turns":[]}},{"id":"outer-wrong","gemini":{"id":"g-other","turns":[]}},{"id":"x","gemini":{"id":"g-claimed","turns":[]}},{"id":"y","gemini":{"id":"","turns":[]}}"#;
    let old=format!(r#"{{"dir":{},"panes":[[{rows}],[]]}}"#,crate::json::quote(&general.to_string_lossy()));
    adopt(&Json::parse(&old).unwrap());
    assert!(owns(&general,"Gemini","g-inner") && !owns(&root,"Gemini","g-inner"),"外层编号为空时按内层登记");
    assert!(owns(&general,"Gemini","g-other"),"外层另有值时仍按内层登记");
    assert!(owns(&root,"Gemini","outer-wrong") && !owns(&general,"Gemini","outer-wrong"),"外层编号不被当作 Gemini 编号");
    assert!(owns(&root,"Gemini","g-claimed") && !owns(&general,"Gemini","g-claimed"),"已确认的登记不被覆盖");
    assert!(!owns(&general,"Gemini","y") && !owns(&general,"Gemini",""),"内层没有编号的不猜");
    OWNERS.with_borrow_mut(|m|m.clear());
}

// Claude/Codex 成员轮次标记随现场保存，重启后按轮次改写、交给重建过程；Gemini 与临时对话不另存。
#[test]
fn member_turn_marks_survive_restart_and_are_rewritten_by_turn() {
    let (window,[left,_])=setup();
    left.inspect(|a|{
        a.chat.claude=None; a.chat.gemini=None; a.chat.id="t-member".into();
        restore::note_turn(&a.chat,41,0,"第 1/2 步已收到回复 · 尚未交接 · 用时 1.0s","");
        restore::note_turn(&a.chat,42,1,"第 1/2 步已收到回复 · 尚未交接 · 用时 2.0s","");
        // 同一轮再写一次只留最后一条。
        restore::note_turn(&a.chat,42,1,"第 1/2 步已收到回复 · 尚未交接 · 用时 2.5s","");
        a.chat.temporary=true;
        restore::note_turn(&a.chat,43,2,"临时对话不保存","");
        a.chat.temporary=false;
    });
    assert_eq!(restore::turn_notes("Codex","t-member").len(),2);
    let data=snapshot().unwrap();
    drop(window);
    let (_next,[left,_])=setup();
    restore(&Json::parse(&data).unwrap()).unwrap();
    let notes=restore::turn_notes("Codex","t-member");
    assert_eq!(notes.get(&1).map(String::as_str),Some("第 1/2 步已收到回复 · 尚未交接 · 用时 2.5s"));
    left.inspect(|a|{
        a.chat.claude=None; a.chat.gemini=None; a.chat.id="t-member".into();
        let change=|t:&str|crate::window::chat::retag_received(t,1,2,crate::window::chat::Retag::Handed);
        // 只改第 41 轮那一条，第 42 轮同步号的标记不动。
        let (ordinal,hit,text)=restore::retouch_note(&a.chat,41,change).unwrap();
        assert!(ordinal==0 && hit && text=="第 1/2 步已交接 · 用时 1.0s");
        assert!(restore::retouch_note(&a.chat,99,change).is_none(),"没有这一轮时不猜");
    });
    let notes=restore::turn_notes("Codex","t-member");
    assert_eq!(notes[&0],"第 1/2 步已交接 · 用时 1.0s");
    assert!(notes[&1].contains("尚未交接"));
}

// 快照恢复时顺便问草稿保持 BTW 身份：主输入框只恢复主草稿，BTW 文字单独保存，打开 BTW 抽屉时回到 BTW 输入框。
#[test]
fn restored_btw_drafts_keep_their_identity_and_never_become_main_drafts() {
    let saved={
        let (_window,[left,_])=setup();
        let store=TestStore::install();
        left.inspect(|a|{
            a.chat.busy=true;
            a.chat.redirect=Some(true);
            a.draft.replace("主草稿");
            a.set_mode(super::super::super::steer::Mode::Btw);
            a.draft.replace("框里没发的顺便问");
            a.chat.btw_draft="更早的顺便问".into();
        });
        store.overwrite();
        let j=store.read();
        left.inspect(|a|a.chat.busy=false);
        j
    };
    let slot=saved.get("desks").arr().iter().flat_map(|d|d.get("panes").arr()).flat_map(Json::arr).find(|v|value(v,"btw").contains("顺便问")).cloned().unwrap();
    assert_eq!(value(slot.get("draft"),"text"),"主草稿");
    assert!(slot.get("spare").arr().iter().all(|d|!value(d,"text").contains("顺便问")));
    let (_window,[left,_])=setup();
    restore(&saved).unwrap();
    left.inspect(|a|{
        let n=(0..=a.sessions.others.len()).find(|&n|a.slot(n).btw_draft.contains("顺便问")).unwrap();
        a.select_slot(n);
        assert_eq!(a.draft.text(),"主草稿");
        assert!(!a.chat.compose.btw && a.chat.spare.iter().all(|d|!d.0.contains("顺便问")));
        assert!(a.chat.btw_draft.contains("框里没发的顺便问") && a.chat.btw_draft.contains("更早的顺便问"));
        a.open_btw_panel(None,false);
        assert!(a.btw[&a.chat.key].draft.contains("框里没发的顺便问"));
        assert!(!a.chat.busy && a.chat.client.is_none());
    });
}

/// 单独落盘的目录索引比工作现场新时，旧现场里已收进列表或已删除的会话页签不再装回，其余照常。
#[test]
fn a_newer_index_drops_tabs_that_were_closed_into_the_list_or_deleted() {
    catalog::reset();
    let space=Path::new("C:/example");
    catalog::insert_for_test(space,0,"Codex","closed-one","关了",1,"{}");
    catalog::insert_for_test(space,0,"Claude","deleted-one","删了",1,"{}");
    catalog::delete(space,"Claude","deleted-one","").unwrap();
    let j=Json::parse(r#"{"selected":"C:/example","desks":[{"dir":"C:/example","panes":[[{"id":"closed-one"},{"id":"keep"},{"id":"deleted-one","claude":true},{"id":"closed-one","claude":true}],[]]}]}"#).unwrap();
    let out=superseded_removed(&j);
    let rows=out.get("desks").arr()[0].get("panes").arr()[0].arr().iter().map(|v|value(v,"id").to_owned()).collect::<Vec<_>>();
    assert_eq!(rows,["keep","closed-one"],"只去掉同一 AI、同一编号的会话");
    assert_eq!(value(&out,"selected"),"C:/example","其余字段原样保留");
    catalog::reset();
}
