use super::*;
use std::{fs,time::Duration};

struct Fixture(PathBuf);
impl Fixture {
    fn new(text:&str)->Self {
        let dir=std::env::temp_dir().join(format!("dev-relay-{}-{}",std::process::id(),next_key()));
        fs::create_dir(&dir).unwrap();
        let f=Self(dir);
        fs::write(f.path(),text).unwrap();
        f
    }

    fn path(&self)->PathBuf { self.0.join("sample.txt") }
    fn read(&self)->String { fs::read_to_string(self.path()).unwrap() }

    fn job(&self)->Job {
        let peers=["Gemini","Codex","Claude"].into_iter().enumerate().map(|(n,agent)|Address {
            number:1,mode:"只读",side:usize::from(n==0),pane:HWND::default(),key:n as u64+1,turn:0,agent,
        }).collect();
        let mut j=Job::new("E6CF3001".into(),peers,"修改颜色".into());
        j.development=Some(Development::select(&self.0,self.path()).unwrap());
        submit(&mut j,"只改第 2 行");
        j
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _=fs::remove_file(self.path());
        let _=fs::remove_dir(&self.0);
    }
}

fn submit(j:&mut Job,text:&str) {
    assert!(j.state==State::Ready);
    let turn=j.log.len() as u64+1;
    j.sent(turn);
    j.finish(j.current().key,turn,true,Some(text));
}

fn approved(j:&mut Job) {
    j.apply_edit().unwrap();
    assert!(j.state==State::Writing);
    let end=Instant::now()+Duration::from_secs(5);
    while j.state==State::Writing {
        assert!(Instant::now()<end);
        std::thread::sleep(Duration::from_millis(5));
        j.poll_write().unwrap();
    }
    assert_eq!(j.step,Step::Review);
}

#[test]
fn review_returns_to_same_worker_and_requires_a_second_approval() {
    let f=Fixture::new("\u{feff}第一行\r\n蓝色\r\n末行");
    let mut j=f.job();
    assert_eq!(j.stages(),Some((2,4)));
    assert_eq!(crate::relay_text::from_history(&j.message(false)),Some(j.message(true)));
    submit(&mut j,"EDIT E6CF3001-2\n<<<\n蓝色\n===\n绿色\n>>>");
    assert!(matches!(j.state,State::Waiting(_)));
    assert_eq!(f.read(),"\u{feff}第一行\r\n蓝色\r\n末行");
    j.paused=true;
    assert!(j.apply_edit().is_err());
    j.paused=false;
    approved(&mut j);
    assert!(j.message(false).contains("写入后\n绿色"));
    assert_eq!(j.current().agent,"Claude");
    assert_eq!(j.stages(),Some((3,4)));
    submit(&mut j,"RECHECK\n应为青色");
    assert_eq!(j.stages(),Some((3,4)));
    assert_eq!(j.current().key,2);
    submit(&mut j,"EDIT E6CF3001-4\n<<<\n绿色\n===\n青色\n>>>");
    assert!(matches!(j.state,State::Waiting(_)));
    assert_eq!(f.read(),"\u{feff}第一行\r\n绿色\r\n末行");
    approved(&mut j);
    assert_eq!(f.read(),"\u{feff}第一行\r\n青色\r\n末行");
    submit(&mut j,"RECHECK\n仍有疑点");
    assert_eq!(j.current().key,1);
    assert!(j.message(false).contains("仍未通过"));
    submit(&mut j,"已保留修改，尚未通过");
    assert!(j.state==State::Ended);
}

#[test]
fn stale_number_ambiguous_lines_extra_blocks_and_other_paths_cannot_write() {
    let f=Fixture::new("a\na\na\nb\n");
    let target=file::Target::select(&f.0,f.path()).unwrap();
    for value in ["EDIT A\n<<<\na\na\n===\nb\n>>>","EDIT B\n<<<\nb\n===\nc\n>>>",
        "EDIT A\n<<<\nb\n===\nx\n>>>\n<<<\nb\n===\nx\n>>>","EDIT A\n<<<\nb\n===\nx\u{202e}y\n>>>"] {
        assert!(target.parse(value,"A").is_err());
    }
    assert!(file::Target::select(&f.0,f.0.join("../sample.txt")).is_err());
    let other=Fixture::new("elsewhere");
    assert!(file::Target::select(&f.0,other.path()).is_err());
    assert_eq!(f.read(),"a\na\na\nb\n");
}

#[test]
fn competing_edit_before_write_keeps_external_content_and_removes_no_user_file() {
    let f=Fixture::new("唯一");
    let mut t=file::Target::select(&f.0,f.path()).unwrap();
    let e=t.parse("EDIT A\n<<<\n唯一\n===\n新值\n>>>","A").unwrap();
    fs::write(f.path(),"外部变更").unwrap();
    assert!(t.apply(e).is_err());
    assert_eq!(f.read(),"外部变更");
    assert_eq!(fs::read_dir(&f.0).unwrap().count(),1);
}

#[test]
fn oversized_review_prevents_writing_and_stale_report_is_marked_failed() {
    let f=Fixture::new("a\nb\nc\n");
    let mut j=f.job();
    submit(&mut j,"EDIT E6CF3001-2\n<<<\nb\n===\nz\n>>>");
    j.question="x".repeat(chat::MAX_HANDOFF);
    assert!(j.apply_edit().is_err());
    assert_eq!(f.read(),"a\nb\nc\n");
    let mut j=f.job();
    submit(&mut j,"EDIT E6CF3001-2\n<<<\nb\n===\nz\n>>>");
    approved(&mut j);
    submit(&mut j,"PASS\n已读文件");
    fs::write(f.path(),"外部更新").unwrap();
    submit(&mut j,"完成汇总");
    assert!(j.failure.unwrap().contains("过期"));
    assert_eq!(f.read(),"外部更新");
}

#[test]
fn failed_review_check_cannot_pass_and_owner_receives_an_incomplete_report() {
    let f=Fixture::new("blue");
    let mut j=f.job();
    submit(&mut j,"EDIT E6CF3001-2\n<<<\nblue\n===\njade\n>>>");
    approved(&mut j);
    j.sent(3);
    assert!(j.finish(3,3,false,Some("PASS\n检查通过")));
    assert_eq!(j.current().key,1);
    assert!(j.message(false).contains("复核未完成") && !j.message(false).contains("检查通过"));
    submit(&mut j,"请核对失败的操作");
    assert!(j.state==State::Ended && j.failure.is_some());
    assert_eq!(f.read(),"jade");
}

#[test]
fn rejection_and_stale_control_leave_the_file_untouched_and_cannot_restore_as_permission() {
    let f=Fixture::new("blue");
    let (frame,[left,right])=build().unwrap();
    let _window=super::super::super::tests::TestWindow(frame);
    sidebar::install(frame).unwrap();
    let mut j=f.job();
    j.people[0]=right.inspect(|a|Address::at(a,&a.chat));
    j.people[1]=left.inspect(|a|Address::at(a,&a.chat));
    j.sent(j.people[1].turn);
    let job=Rc::new(RefCell::new(j));
    right.inspect(|a|a.chat.relay.bind(&job,"发起"));
    left.inspect(|a|{
        a.chat.relay.bind(&job,"执行");
        a.chat.complete=true;
        a.chat.last_reply=Some("EDIT E6CF3001-2\n<<<\nblue\n===\njade\n>>>".into());
        assert_eq!(finish(a,true),Ok(true));
        assert!(a.chat.tasks.relay_edit());
        assert_eq!(waiting(a,&a.chat),"null");
        a.draft.replace("独立草稿");
        a.click_bar(41.,900.);
        let key=a.chat.tasks.current_key().unwrap();
        a.reply(false);
        assert_eq!(f.read(),"blue");
        assert!(a.decide_edit(key+1,true).is_err());
        assert!(a.decide_relay(key,Some("允许")).is_err());
        a.decide_edit(key,false).unwrap();
        assert!(a.decide_edit(key,true).is_err());
        assert_eq!(a.draft.text(),"独立草稿");
        assert_eq!(activity(a),[0,0,0]);
    });
    assert_eq!(f.read(),"blue");
    assert!(job.borrow().state==State::Ended);
}

/// 规则 7：单文件研发协作只在汇总步骤加精简排版引导；执行的 EDIT 格式与复核的 PASS/RECHECK 格式不加，用户原文不动，重开仍能还原。
#[test]
fn single_file_summary_alone_carries_the_layout_guide() {
    let f=Fixture::new("第一行\n蓝色\n末行");
    let mut j=f.job();
    let guide=crate::protocol::STYLE_GUIDE;
    assert!(!j.message(false).contains(guide),"执行步骤保持固定格式");
    submit(&mut j,"EDIT E6CF3001-2\n<<<\n蓝色\n===\n绿色\n>>>");
    approved(&mut j);
    assert!(!j.message(false).contains(guide),"复核步骤保持固定格式");
    submit(&mut j,"PASS\n已核对");
    assert_eq!(j.step,Step::Report);
    let sent=j.message(false);
    assert!(sent.contains(guide) && sent.contains("修改颜色"),"{sent}");
    assert!(!j.message(true).contains(guide),"界面显示的原文不加");
    assert_eq!(crate::relay_text::from_history(&sent),Some(j.message(true)));
}
