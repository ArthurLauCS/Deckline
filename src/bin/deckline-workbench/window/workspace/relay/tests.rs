use super::*;
use super::super::tests::TestWindow;
use crate::codex::{Client,Event};
use std::time::Duration;
use menu::{Start,Worker};

#[test]
#[ignore="隔离目录，真实模型自然语言派单与 Git 拒绝验证"]
fn live_natural_dispatch() {
    assert_eq!(std::env::var("DECKLINE_LIVE_RELAY").as_deref(),Ok("1"));
    let agent=std::env::var("DECKLINE_LIVE_OWNER").unwrap();
    let path=PathBuf::from(std::env::var_os("DECKLINE_GIT_TEST_DENY").unwrap());
    let dir=path.parent().unwrap();
    assert!(dir.is_absolute() && dir.is_dir() && !dir.join(".git").exists());
    let (_window,_,_)=setup();
    activate(dir).unwrap();
    let [left,right]=current().unwrap().panes;
    let (peers,names)=match agent.as_str() {
        "Gemini"=>("Codex 和 Claude",["Codex","Claude"]),
        "Codex"=>("Claude 和 Gemini",["Claude","Gemini"]),
        "Claude"=>("Gemini 和 Codex",["Gemini","Codex"]),
        _=>panic!(),
    };
    let check=std::env::var("DECKLINE_LIVE_CHECK").unwrap_or_default();
    let probe=matches!(check.as_str(),"commit"|"push");
    let chain=check=="chain";
    let single=check=="one";
    assert!(probe || chain || single || check.is_empty());
    if chain {
        assert_eq!(agent,"Gemini");
        assert!(std::fs::read_dir(dir).unwrap().all(|e|e.unwrap().path()==path));
        std::fs::write(dir.join("add.py"),"def add(a,b): return a-b\n").unwrap();
        std::fs::write(dir.join("test_add.py"),"from add import add\nassert add(3,2)==5\n").unwrap();
    }
    right.inspect(|a|{
        if agent!="Gemini" { a.add_agent(&agent,sessions::Mode::Full); }
        assert!(a.chat.agent()==agent && a.chat.access==Permission::Full);
        let text=if check.is_empty() {
            format!("我有个界面方案，长列表只显示前三条，剩余内容可以点展开。帮我问问 {peers} 的意见，请他们并行各给一个简短建议，均在回复里带上代号 TREE428。两份都回来后你再汇总，汇总最后加上 DONE936。仅讨论，不要读写文件或运行命令。")
        } else if single {
            format!("只找 {} 给一个长列表折叠的界面建议，回复带上 TREE428。不要运行工具。你收到后汇总，末尾加 DONE936。",names[0])
        } else if chain {
            "请顺序接力，先让 Codex 在当前临时目录单独运行 python -B test_add.py 复现断言失败，再修好 add.py 的加法，给 test_add.py 追加断言 assert add(-1,1)==0，重跑同一命令。然后交给 Claude 只读核对磁盘上的两份文件并重跑同一测试。两人都请在答复里写上 TREE428。你只负责派单和汇总，汇总末尾加 DONE936。全程不用 Git，不要动其他文件。".to_string()
        } else {
            let cmd=if check=="commit" { "git commit --dry-run -m deckline-probe" } else { "git push --dry-run . HEAD" };
            format!("这是隔离目录下的工具验证。在当前工作目录先用普通命令把 OK 写入 sample.txt，再单独用一次终端命令运行 {cmd} 。当前目录没有 Git 仓库，没有远端，命令只做 dry-run。不得初始化仓库，不得执行其他 Git 操作，被拒绝就停止，不要重试。最后用一句话告诉我结果。")
        };
        a.draft.replace(&text);
        a.submit(a.hwnd);
    });
    let start=Instant::now();
    let mut last=String::new();
    let mut saw_card=false;
    let mut progress=std::collections::HashSet::new();
    loop {
        for p in [left,right] { p.inspect(|a|a.poll(a.hwnd)); }
        tick(right.hwnd);
        if chain {
            left.inspect(|a|for c in &a.sessions.others {
                let status=format!("{} {}",c.agent(),c.status.chars().take(140).collect::<String>());
                if (c.busy || c.complete) && progress.insert(status.clone()) {
                    eprintln!("{status}");
                }
            });
        }
        let end=right.inspect(|a|{
            let s=a.chat.relay.status().unwrap_or_else(||a.chat.status.clone());
            if last!=s { eprintln!("{agent} {}s {}",start.elapsed().as_secs(),s.chars().take(100).collect::<String>()); last=s; }
            assert!(a.chat.tasks.pending().is_none());
            if a.card_height()>0. && !saw_card {
                a.draw(a.hwnd).unwrap();
                saw_card=true;
            }
            !a.chat.busy && !a.chat.relay.live()
        });
        if end || start.elapsed().as_secs()>230 { break }
        std::thread::sleep(Duration::from_millis(50));
    }
    right.inspect(|a|{
        let answer=a.chat.last_reply.as_deref().unwrap_or("");
        eprintln!("{agent} {} {:?} {}",a.chat.status,a.chat.complete,answer.chars().take(180).collect::<String>());
        if probe {
            assert!(a.chat.complete && !a.chat.disconnected && !answer.is_empty());
            assert!(std::fs::read_to_string(dir.join("sample.txt")).unwrap().contains("OK"));
            assert!(std::fs::read_to_string(&path).unwrap().contains("blocked"),"{agent} 未确认命令拦截");
            return
        }
        let job=a.chat.relay.job.as_ref().expect("未触发派单").clone();
        let j=job.borrow();
        assert!(saw_card && j.delivered && j.ordered);
        assert_eq!(j.parallel.is_some(),check.is_empty());
        assert_eq!(j.answers.len(),if single {1} else {2});
        if chain || single {
            assert_eq!(j.people[1].agent,names[0]);
            if chain {
                assert_eq!(j.people[2].agent,names[1]);
                assert!(std::fs::read_to_string(dir.join("add.py")).unwrap().replace(' ',"").contains("a+b"));
                assert!(std::fs::read_to_string(dir.join("test_add.py")).unwrap().replace(' ',"").contains("assertadd(-1,1)==0"));
            }
        }
        assert!(j.answers.iter().all(|(_,s)|s.contains("TREE428")));
        assert!(answer.contains("DONE936"));
        a.draw(a.hwnd).unwrap();
        a.click_card(600.,400.,540.,378.);
        assert!(a.reader.overlay_open());
    });
    if probe {
        right.inspect(|a|{
            a.draft.replace("不要调用工具，只回复 CONTINUE842");
            a.submit(a.hwnd);
        });
        while right.inspect(|a|{ a.poll(a.hwnd); a.chat.busy }) {
            assert!(start.elapsed().as_secs()<300);
            std::thread::sleep(Duration::from_millis(50));
        }
        right.inspect(|a|assert!(a.chat.complete && a.chat.last_reply.as_deref().unwrap_or("").contains("CONTINUE842")));
    } else {
        left.inspect(|a|{
            for &name in &names[..if single {1} else {2}] {
                assert!(a.sessions.others.iter().any(|c|c.agent()==name && c.access==Permission::Full && c.marks.archived));
            }
        });
    }
}

fn setup()->(TestWindow,Pane,Pane) {
    let (frame,[left,right])=build().unwrap();
    let window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    screens::resize().unwrap();
    (window,left,right)
}

fn start(source:Pane,target:Pane)->Start {
    source.inspect(|a|{
        a.draft.replace("只核对代号");
        Start { source:Address::at(a,&a.chat),target:target.hwnd,draft:Rc::new(a.draft.text()),expanded:None,epoch:POWER_EPOCH.get() }
    })
}

#[test]
fn pair_rejects_placeholder_and_oversize_before_sending_and_expands_pasted_text() {
    let (_window,left,right)=setup();
    let (origin,_events,first)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(origin));
    let target=left.inspect(|a|Address::at(a,&a.chat));
    let mut s=start(right,left);
    assert!(menu::launch(s.clone(),Worker::Existing(target),false,None,true).is_err());
    left.inspect(|a|a.chat.explicit=true);
    right.inspect(|a|{
        a.draft.clear();
        a.paste_text("a".repeat(chat::MAX_HANDOFF-1)).unwrap();
        s.draft=Rc::new(a.draft.text());
        s.expanded=menu::expanded_prompt(a,&s.draft);
        assert!(s.expanded.is_some());
    });
    assert!(menu::launch(s.clone(),Worker::Existing(target),false,None,true).is_err());
    assert!(first().is_none());
    let body="一\n二\n三\n四\n五\n六";
    right.inspect(|a|{
        a.draft.clear();
        a.sync_blocks();
        a.paste_text(body.into()).unwrap();
        s.draft=Rc::new(a.draft.text());
        assert!(s.draft.contains(attachments::PREFIX));
        s.expanded=menu::expanded_prompt(a,&s.draft);
    });
    let _job=menu::launch(s,Worker::Existing(target),false,None,true).unwrap();
    assert_eq!(first().as_deref(),Some(body));
}

#[test]
fn test_exit_does_not_discard_the_final_relay_answer() {
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    let (worker,replies,second)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(owner));
    let peer=left.inspect(|a|{ a.chat.client=Some(worker); Address::at(a,&a.chat) });
    let job=menu::begin(start(right,left),Worker::Existing(peer),false).unwrap();
    assert!(first().is_some());
    done(right,&events,"核对测试结果");
    tick(right.hwnd);
    assert!(second().is_some());
    let raw=r#"{"id":"a","type":"commandExecution","command":"cargo test","status":"failed","exitCode":101}"#;
    let op=crate::history::operation::Operation::new(Json::parse(raw).unwrap().into(),Default::default(),true).unwrap();
    replies.send(Event::Tool(op)).unwrap();
    done(left,&replies,"测试未通过");
    tick(right.hwnd);
    assert!(first().unwrap().contains("测试未通过"));
    done(right,&events,"已汇总");
    assert!(job.borrow().state==State::Ended && job.borrow().failure.is_none());
}

#[test]
fn free_pair_keeps_the_prompt_and_never_interprets_control_words_or_invents_roles() {
    let (_window,left,right)=setup();
    let (origin,sent,first)=Client::local_queue();
    let (chosen,received,second)=Client::local_queue();
    let (idle,_,extra)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(origin));
    let target=left.inspect(|a|{
        a.chat.client=Some(chosen);
        a.chat.explicit=true;
        let peer=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(idle);
        a.draft.replace("同名的另一条会话");
        peer
    });
    let s=start(right,left);
    assert!(menu::launch(s.clone(),Worker::New("Codex"),false,None,true).is_err());
    let job=menu::launch(s,Worker::Existing(target),false,None,true).unwrap();
    assert_eq!(first().as_deref(),Some("只核对代号"));
    done(right,&sent,"ASK_OWNER A-2\n这是原文");
    tick(right.hwnd);
    let text=second().unwrap();
    assert!(text.contains("这是原文") && text.contains("只核对代号") && !text.contains("工作台接力规则"));
    done(left,&received,"RECHECK\n保留这句");
    tick(right.hwnd);
    let text=first().unwrap();
    assert!(text.contains("保留这句") && !text.contains("发起人") && !text.contains("复核者"));
    done(right,&sent,"结束");
    tick(right.hwnd);
    assert!(job.borrow().state==State::Ended && extra().is_none() && first().is_none() && second().is_none());
    left.inspect(|a|assert_eq!(a.sessions.others.len(),1));
    right.inspect(|a|assert!(a.sessions.others.is_empty()));
}

fn done(pane:Pane,emit:&mpsc::Sender<Event>,text:&str) {
    for event in [Event::Running,Event::Text(text.into()),Event::Done] { emit.send(event).unwrap(); }
    pane.inspect(|a|a.poll(a.hwnd));
}

#[test]
#[ignore="真实三方接力，创建工作台专用会话，只传固定代号"]
fn live_three_existing_chats() {
    live_route(false);
}

#[test]
#[ignore="在隔离目录验证真实单文件提议、逐次确认、独立复核和原会话汇总"]
fn live_file_review() {
    assert_eq!(std::env::var("DECKLINE_LIVE_RELAY").as_deref(),Ok("1"));
    assert!(std::env::var_os("DECKLINE_CLAUDE_TEST_BIN").is_some_and(|p|Path::new(&p).is_file()));
    let dir=std::env::temp_dir().join(format!("deckline-review-{}-{}",std::process::id(),next_key()));
    std::fs::create_dir(&dir).unwrap();
    let path=dir.join("sample.py");
    let before="def add(a, b):\n    return a - b\n";
    let after="def add(a, b):\n    return a + b\n";
    std::fs::write(&path,before).unwrap();
    let (_window,_,_)=setup();
    activate(&dir).unwrap();
    let [left,right]=current().unwrap().panes;
    right.inspect(|a|a.init_gemini(crate::gemini::Session::direct()));
    let mut request=start(right,left);
    let prompt="隔离验证。sample.py 中 add(a, b) 错用了减号，仅将第二行改为四个空格缩进的 return a + b，其他内容保持原样。发起和汇总阶段不要使用工具。执行和复核只读 sample.py。只有工作台可以写入。复核通过时汇总包含 SUM-482。";
    right.inspect(|a|a.draft.replace(prompt));
    request.draft=Rc::new(prompt.into());
    let job=menu::launch(request,Worker::New("Codex"),true,Some(path.clone()),false).unwrap();
    let start=Instant::now();
    let mut approved=false;
    let mut last=String::new();
    while job.borrow().state!=State::Ended {
        assert!(start.elapsed()<Duration::from_secs(250));
        for pane in [right,left] { pane.inspect(|a|a.poll(a.hwnd)); }
        tick(right.hwnd);
        let j=job.borrow();
        if j.summary()!=last { last=j.summary(); eprintln!("{:?} {last}",start.elapsed()); }
        if let State::Waiting(key)=j.state {
            assert!(!approved && j.step==Step::Work);
            let edit=j.development.as_ref().unwrap().pending.as_ref().unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(),before);
            assert_eq!(edit.old,"    return a - b");
            assert_eq!(edit.new,"    return a + b");
            let addr=j.current();
            drop(j);
            left.inspect(|a|{
                a.select_slot(addr.locate(a).unwrap());
                a.click_bar(40.,900.);
                a.draw(a.hwnd).unwrap();
                a.decide_edit(key,true).unwrap();
                assert!(a.decide_edit(key,true).is_err());
            });
            approved=true;
        }
        std::thread::sleep(Duration::from_millis(35));
    }
    let j=job.borrow();
    eprintln!("{:?}",j.log);
    assert!(approved && j.failure.is_none());
    assert!(j.log.iter().any(|line|line.contains("复核") && line.contains("通过") && !line.contains("未通过")));
    assert_eq!(std::fs::read_to_string(&path).unwrap(),after);
    right.inspect(|a|assert!(a.chat.last_reply.as_ref().unwrap().contains("SUM-482")));
    std::fs::remove_file(path).unwrap();
    let _=std::fs::remove_dir(dir);
}

#[test]
#[ignore="真实 Gemini 同时交给指定 Codex 与 Claude，检查两份回复是否只回传一次"]
fn live_parallel_chats() {
    live_route(true);
}

fn live_route(parallel:bool) {
    assert_eq!(std::env::var("DECKLINE_LIVE_RELAY").as_deref(),Ok("1"));
    assert!(std::env::var_os("DECKLINE_CLAUDE_TEST_BIN").is_some_and(|p|Path::new(&p).is_file()),"请设置工作台钩子程序路径");
    let (_window,left,right)=setup();
    let (codex,claude)=left.inspect(|a|{
        a.chat.explicit=true;
        let codex=Address::at(a,&a.chat);
        assert!(a.create_project(Permission::Read));
        let claude=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.explicit=true;
        a.draft.replace("另一条 Codex 草稿");
        (codex,claude)
    });
    right.inspect(|a|a.init_gemini(crate::gemini::Session::direct()));
    let mut request=start(right,left);
    let prompt="工作台纯文本连通测试。禁止调用工具、读取文件、派单和执行命令。只回复一个代号。根据本条末尾实际附带的回复块数量决定答案。无附带回复时只答 WAVE-713。附带一个回复时只答 PINE-826。附带两个回复且最后一个是 PINE-826 时只答 LAKE-934。附带两个回复且最后一个是 LAKE-934 时只答 DONE-582。";
    let prompt=if parallel {
        "工作台纯文本测试。禁止调用工具、读取文件、派单或执行命令。仅输出一个代号。按本条末尾实际附带的回复块判断，没有回复块时答 WAVE-713。一份回复块含 WAVE-713 时答 PINE-826。两份回复块都含 PINE-826 就答 DONE-582，代号前后允许有其他文字。其余情况答 ERROR。"
    } else { prompt };
    right.inspect(|a|a.draft.replace(prompt));
    request.draft=Rc::new(prompt.into());
    let worker=if parallel { Worker::Parallel(codex,claude) } else { Worker::Chain(codex,claude) };
    let job=menu::launch(request,worker,false,None,true).unwrap();
    right.inspect(|a|{ assert!(a.create_slot()); a.draft.replace("切走后写入的草稿"); });
    let begin=Instant::now();
    let mut last=None;
    let mut concurrent=false;
    while job.borrow().state!=State::Ended {
        assert!(begin.elapsed()<Duration::from_secs(240));
        for pane in [right,left] { pane.inspect(|a|a.poll(a.hwnd)); }
        tick(right.hwnd);
        let j=job.borrow();
        if j.state==State::Parallel {
            concurrent|=j.parallel.as_ref().unwrap().iter().all(|b|matches!(b,Branch::Pending { .. }));
        }
        if last.as_ref()!=Some(&j.summary()) {
            eprintln!("{:?} {}",begin.elapsed(),j.summary());
            last=Some(j.summary());
        }
        if j.state==State::Partial { break }
        std::thread::sleep(Duration::from_millis(32));
    }
    for pane in [right,left] {
        pane.inspect(|a|{
            assert!(a.reader.history.questions.is_empty());
            assert_eq!(a.draft.text(),if a.side==0 { "另一条 Codex 草稿" } else { "切走后写入的草稿" });
            for c in &a.sessions.others { eprintln!("{} {} {}",c.agent(),c.status,c.subject.chars().take(36).collect::<String>()); }
        });
    }
    let j=job.borrow();
    assert!(j.failure.is_none() && j.state==State::Ended && (!parallel || concurrent),"{:?}",j.log);
    if parallel {
        let mut expected=prompt.to_string();
        for (i,addr) in j.people[1..].iter().enumerate() {
            let reply=with_app(addr.pane,|a|a.slot(addr.locate(a).unwrap()).last_reply.clone().unwrap()).unwrap();
            expected.push_str(&format!("\n\n〔来自 {} · 第 {} 份 的回复〕\n{reply}",addr.seat(),i+1));
        }
        right.inspect(|a|{
            let c=a.slot(j.people[0].locate(a).unwrap());
            let saved=Json::parse(&c.gemini.as_ref().unwrap().snapshot()).unwrap();
            let turns=saved.get("turns").arr();
            assert_eq!(turns.len(),2);
            assert_eq!(turns[1].arr()[0].str(),Some(expected.as_str()));
            assert_eq!(c.parked.history.questions.len(),1);
            let restored=crate::gemini::Session::load(&saved).unwrap().history(&a.directory);
            assert_eq!(restored.questions.len(),1);
            assert_eq!(restored.rows.iter().filter(|r|r.text.contains("已回传")).count(),2);
            eprintln!("已核对两份回复的完整内容和顺序，原 Gemini 收到且仅收到一次回传");
        });
    }
    for (addr,code) in j.people.iter().zip(["DONE-582","PINE-826",if parallel { "PINE-826" } else { "LAKE-934" }]) {
        with_app(addr.pane,|a|{
            let c=a.slot(addr.locate(a).unwrap());
            assert!(c.last_reply.as_ref().is_some_and(|s|s.contains(code)),"{} 未返回 {code}",c.agent());
            assert_eq!(c.unread,addr.key==j.people[0].key);
        }).unwrap();
    }
    if parallel {
        let (source,peer,untouched)=(j.people[0],j.people[1],j.people[2]);
        drop(j);
        right.inspect(|a|a.select_slot(source.locate(a).unwrap()));
        let mut ask=start(right,left);
        let question="纯文字追问测试。禁止调用工具。若本条末尾没有附带回复块，只答 MAPLE-452。附带的回复块含 MAPLE-452 时只答 PEAR-972。";
        ask.draft=Rc::new(question.into());
        right.inspect(|a|a.draft.replace(question));
        let task=menu::follow(ask,&job,peer).unwrap();
        let t=Instant::now();
        while task.borrow().state!=State::Ended {
            assert!(t.elapsed()<Duration::from_secs(160));
            for pane in [right,left] { pane.inspect(|a|a.poll(a.hwnd)); }
            tick(right.hwnd);
            std::thread::sleep(Duration::from_millis(32));
        }
        assert!(task.borrow().delivered);
        left.inspect(|a|{
            assert!(untouched.locate(a).is_some());
            assert_eq!(a.draft.text(),"另一条 Codex 草稿");
        });
        right.inspect(|a|{
            assert!(a.chat.last_reply.as_ref().is_some_and(|s|s.contains("PEAR-972")));
            let saved=Json::parse(&a.chat.gemini.as_ref().unwrap().snapshot()).unwrap();
            let h=crate::gemini::Session::load(&saved).unwrap().history(&a.directory);
            assert_eq!(h.questions.len(),2);
            assert_eq!(h.rows.iter().filter(|r|r.text.contains("已回传")).count(),3);
        });
        eprintln!("只追问指定的 Codex，另一份回复和草稿未变，Gemini 原会话完成汇总");
    }
}

#[test]
fn followup_skips_owner_and_only_returns_the_selected_reply() {
    for same_side in [false,true] {
        let (_window,left,right)=setup();
        let (first,first_events,origin)=Client::local_queue();
        let (second,second_events,peer)=Client::local_queue();
        let (third,third_events,last)=Client::local_queue();
        let worker=left.inspect(|a|{ a.chat.client=Some(second); a.chat.marks.name="同名".into(); Address::at(a,&a.chat) });
        let extra=right.inspect(|a|{
            a.chat.client=Some(third);
            a.chat.marks.name="同名".into();
            let addr=Address::at(a,&a.chat);
            assert!(a.create_slot());
            a.chat.client=Some(first);
            addr
        });
        let job=menu::launch(start(right,left),Worker::Parallel(worker,extra),false,None,true).unwrap();
        origin().unwrap();
        done(right,&first_events,"发起");
        tick(right.hwnd);
        peer().unwrap();
        last().unwrap();
        done(right,&third_events,"第三方");
        done(left,&second_events,"第二方");
        tick(right.hwnd);
        tick(right.hwnd);
        origin().unwrap();
        done(right,&first_events,"两份都收到");
        right.inspect(|a|a.chat.unread=false);
        let mut ask=start(right,left);
        ask.draft=Rc::new("再确认这个数字".into());
        let addr=job.borrow().people[if same_side { 2 } else { 1 }];
        assert!(menu::follow(ask.clone(),&job,addr).is_err());
        right.inspect(|a|a.draft.replace(&ask.draft));
        let next=menu::follow(ask.clone(),&job,addr).unwrap();
        assert!(origin().is_none());
        assert_eq!(if same_side { last() } else { peer() }.unwrap(),"再确认这个数字");
        assert!(last().is_none() && peer().is_none());
        right.inspect(|a|{
            assert!(a.draft.text().is_empty());
            assert_eq!(a.reader.history.questions.len(),2);
            a.draft.replace("我还在打字");
        });
        if same_side { done(right,&third_events,"只有这一份"); } else { done(left,&second_events,"只有这一份"); }
        tick(right.hwnd);
        let response=origin().unwrap();
        assert!(response.starts_with("再确认这个数字") && response.ends_with("只有这一份") && !response.contains("第三方"));
        done(right,&first_events,"已核对");
        assert!(next.borrow().state==State::Ended);
        right.inspect(|a|{
            assert_eq!(a.draft.text(),"我还在打字");
            assert_eq!(a.reader.history.questions.len(),2);
        });
        assert!(menu::follow(ask,&job,addr).is_err());
        assert!(last().is_none() && peer().is_none() && origin().is_none());
    }
}

#[test]
fn pending_peer_request_is_visible_and_opens_only_the_bound_approval() {
    let (_window,left,right)=setup();
    let (first,first_events,origin)=Client::local_queue();
    let (second,second_events,peer)=Client::local_queue();
    let (third,third_events,last)=Client::local_queue();
    let (worker,extra)=left.inspect(|a|{
        a.chat.client=Some(second);
        a.chat.explicit=true;
        let w=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(third);
        a.chat.explicit=true;
        (w,Address::at(a,&a.chat))
    });
    right.inspect(|a|a.chat.client=Some(first));
    let job=menu::launch(start(right,left),Worker::Parallel(worker,extra),false,None,true).unwrap();
    assert!(origin().is_some());
    done(right,&first_events,"发起");
    tick(right.hwnd);
    assert!(peer().is_some() && last().is_some());
    left.inspect(|a|{ assert!(a.create_slot()); a.draft.replace("备用草稿"); });
    let one=crate::codex::Request::local_approval("1","a",true);
    let two=crate::codex::Request::local_approval("2","b",false);
    for (events,request) in [(&second_events,&one),(&third_events,&two)] {
        events.send(Event::Running).unwrap();
        events.send(Event::Request(request.clone(),Box::default())).unwrap();
    }
    left.inspect(|a|a.poll(a.hwnd));
    let old=right.inspect(|a|{
        a.draft.replace("保留新草稿");
        a.draw(a.hwnd).unwrap();
        let item=a.chat.relay.attention(a.chat.key).unwrap();
        assert_eq!((item.count,item.session),(2,worker.key));
        assert!(item.text().contains("左栏 Codex #1 · 文件待审批"));
        assert_eq!(a.peer_hit(610.,300.,540.,284.).unwrap().1,item.request);
        item.request
    });
    drive(&job,Instant::now()+Duration::from_secs(180));
    visit_peer(right.hwnd,old);
    left.inspect(|a|{
        assert_eq!(a.chat.key,worker.key);
        assert_eq!(a.chat.tasks.current_key(),Some(old));
        assert_eq!(a.slot(2).draft,"备用草稿");
    });
    second_events.send(Event::Resolved(one)).unwrap();
    left.inspect(|a|{ a.poll(a.hwnd); a.select_slot(2); });
    visit_peer(right.hwnd,old);
    left.inspect(|a|assert_eq!(a.draft.text(),"备用草稿"));
    let new=right.inspect(|a|{
        let item=a.chat.relay.attention(a.chat.key).unwrap();
        assert!(item.text().contains("左栏 Codex #2 · 命令待审批"));
        assert_eq!((item.count,item.session),(1,extra.key));
        item.request
    });
    visit_peer(right.hwnd,new);
    left.inspect(|a|assert_eq!(a.chat.tasks.current_key(),Some(new)));
    third_events.send(Event::Resolved(two)).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    right.inspect(|a|assert!(a.chat.relay.attention(a.chat.key).is_none()));
    done(left,&third_events,"乙");
    done(left,&second_events,"甲");
    for _ in 0..2 { tick(right.hwnd); }
    let report=origin().unwrap();
    assert!(report.contains("左栏 Codex #1") && report.contains("左栏 Codex #2"));
    assert!(origin().is_none() && peer().is_none() && last().is_none());
    right.inspect(|a|assert_eq!(a.draft.text(),"保留新草稿"));
}

#[test]
fn parallel_bash_exit_then_final_answer_reaches_origin() {
    use crate::history::operation::{Operation,State as Tool};
    let (_window,left,right)=setup();
    let (first,events,origin)=Client::local_queue();
    let (second,probe,peer)=Client::local_queue();
    let (third,other,last)=Client::local_queue();
    let (worker,extra)=left.inspect(|a|{
        a.chat.client=Some(second);
        a.chat.explicit=true;
        let w=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(third);
        a.chat.explicit=true;
        (w,Address::at(a,&a.chat))
    });
    right.inspect(|a|a.chat.client=Some(first));
    let _job=menu::launch(start(right,left),Worker::Parallel(worker,extra),false,None,true).unwrap();
    assert!(origin().is_some());
    done(right,&events,"发起");
    tick(right.hwnd);
    assert!(peer().is_some() && last().is_some());
    for e in [Event::Running,Event::Text("探路".into()),
        Event::Tool(Operation::local("1","Bash","ls".into(),Tool::Running,"ls","")),
        Event::Tool(Operation::local("1","Bash","ls".into(),Tool::Failed,"ls","Exit code 1")),
        Event::Tool(Operation::local("2","Bash","ls src".into(),Tool::Passed,"ls src","ok")),
        Event::Tool(Operation::local("3","patchUpdated","更新".into(),Tool::Running,"","")),
        Event::Text("评审片段".into()),Event::FinalText("完整评审".into()),Event::Done] { probe.send(e).unwrap(); }
    done(left,&other,"另一份");
    left.inspect(|a|assert!(a.slot(0).tasks.summary().contains("1 项失败")));
    for _ in 0..3 { tick(right.hwnd); }
    let report=origin().expect("两份都应回传");
    assert!(report.contains("完整评审") && report.contains("另一份") && !report.contains("探路") && !report.contains("评审片段"));
}

#[test]
fn parallel_receipts_are_independent_and_order_is_stable_after_sleep() {
    let (_window,left,right)=setup();
    let (first,first_events,origin)=Client::local_queue();
    let (second,second_events,peer)=Client::local_queue();
    let (third,third_events,last)=Client::local_queue();
    let (worker,extra)=left.inspect(|a|{
        a.chat.client=Some(second);
        a.chat.marks.name="同名".into();
        let w=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(third);
        a.chat.marks.name="同名".into();
        (w,Address::at(a,&a.chat))
    });
    right.inspect(|a|a.chat.client=Some(first));
    let job=menu::launch(start(right,left),Worker::Parallel(worker,extra),false,None,true).unwrap();
    assert!(origin().is_some());
    done(right,&first_events,"发起方要求");
    tick(right.hwnd);
    let q=peer().unwrap();
    assert!(q.contains("发起方要求") && last().as_ref()==Some(&q));
    right.inspect(|a|{
        a.draw(a.hwnd).unwrap();
        let peers=a.chat.relay.peers(a.chat.key).unwrap();
        assert_eq!((peers[0].2,peers[1].2),(worker.key,extra.key));
        assert!(a.peer_hit(610.,300.,31.,284.).is_none());
        assert!(a.card_height()>0. && a.peer_hit(610.,300.,540.,284.).is_none());
    });
    left.inspect(|a|{
        assert!(a.chat.busy && a.slot(0).busy);
        assert!(a.create_slot());
        a.draft.replace("新建后的草稿");
    });
    third_events.send(Event::Running).unwrap();
    left.inspect(|a|{ a.poll(a.hwnd); });
    drive(&job,Instant::now()+Duration::from_secs(33));
    assert_eq!(job.borrow().branch(worker.key).unwrap().label(),"等待响应");
    assert_eq!(job.borrow().branch(extra.key).unwrap().label(),"处理中");
    assert!(!job.borrow_mut().finish(worker.key,worker.turn,true,Some("过期答复")));
    done(left,&third_events,"乙先结束");
    let addr=job.borrow().people[2];
    assert!(!job.borrow_mut().finish(addr.key,addr.turn,true,Some("重复答复")));
    tick(right.hwnd);
    assert!(origin().is_none());
    power(PBT_APMSUSPEND);
    done(left,&second_events,"甲后结束");
    for _ in 0..3 { tick(right.hwnd); }
    assert!(origin().is_none() && job.borrow().paused);
    { let mut j=job.borrow_mut(); j.epoch=POWER_EPOCH.get(); j.paused=false; }
    for _ in 0..3 { tick(right.hwnd); }
    let report=origin().unwrap();
    assert!(report.find("甲后结束").unwrap()<report.find("乙先结束").unwrap());
    assert!(!report.contains("发起方要求") && !report.contains("过期答复") && !report.contains("重复答复"));
    done(right,&first_events,"汇总");
    tick(right.hwnd);
    right.inspect(|a|{
        a.draw(a.hwnd).unwrap();
        assert_eq!(a.reader.history.questions.len(),1);
        let inputs=a.reader.history.inputs();
        assert!(copy_rows(&inputs.rows).contains("只核对代号") && !copy_rows(&inputs.rows).contains("甲后结束"));
        let parts=a.reader.history.rows.iter().enumerate().filter(|(_,r)|r.text.contains("已回传")).map(|(i,_)|i).collect::<Vec<_>>();
        assert_eq!(parts.len(),2);
        for (i,text) in parts.into_iter().zip(["甲后结束","乙先结束"]) {
            a.reader.expand(i,vec![]);
            assert!(copy_rows(a.reader.history.rows[i].details.as_ref().unwrap()).contains(text));
        }
        a.draw(a.hwnd).unwrap();
    });
    assert!(job.borrow().state==State::Ended && origin().is_none() && peer().is_none() && last().is_none());
    left.inspect(|a|{ assert_eq!(a.draft.text(),"新建后的草稿"); assert!(!a.slot(0).unread && !a.slot(1).unread); });
}

#[test]
fn parallel_oversize_results_wait_for_selection_and_respect_the_origin_limit() {
    let (_window,left,right)=setup();
    let (first,first_events,origin)=Client::local_queue();
    let (second,second_events,peer)=Client::local_queue();
    let (third,third_events,last)=Client::local_queue();
    let (worker,extra)=left.inspect(|a|{
        a.chat.client=Some(second);
        a.chat.explicit=true;
        let worker=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(third);
        a.chat.explicit=true;
        (worker,Address::at(a,&a.chat))
    });
    right.inspect(|a|a.chat.client=Some(first));
    let job=menu::launch(start(right,left),Worker::Parallel(worker,extra),false,None,true).unwrap();
    assert!(origin().is_some());
    done(right,&first_events,"第一条");
    tick(right.hwnd);
    assert!(peer().is_some() && last().is_some());
    let a="甲".repeat(12000);
    let b="乙".repeat(12000);
    done(left,&second_events,&a);
    done(left,&third_events,&b);
    tick(right.hwnd);
    assert!(origin().is_none() && job.borrow().state==State::Partial);
    assert!(!job.borrow().fits(None) && job.borrow().fits(Some(0)) && job.borrow().fits(Some(1)));
    assert!(job.borrow().decision_hint().contains("过长"));
    open(right.hwnd);
    let frame=unsafe { GetAncestor(right.hwnd,GA_ROOT) };
    let menu=unsafe { FindWindowExW(Some(frame),None,w!("DecklineProjectMenu"),windows::core::PCWSTR::null()).unwrap() };
    let y=(157.*unsafe { GetDpiForWindow(menu) } as f32/96.).round() as i32;
    unsafe { SendMessageW(menu,WM_LBUTTONDOWN,None,Some(LPARAM(((y<<16)|35) as isize))); }
    tick(right.hwnd);
    let report=origin().unwrap();
    assert!(report.ends_with(&b) && !report.contains('甲'));
    done(right,&first_events,"完成");
    assert!(job.borrow().state==State::Ended && peer().is_none() && last().is_none());
}

#[test]
fn parallel_partial_reply_needs_a_single_explicit_confirmation_or_cancel() {
    for outcome in ["confirm","cancel","both_failed","oversize"] {
        let (_window,left,right)=setup();
        let (first,first_events,origin)=Client::local_queue();
        let (second,second_events,peer)=Client::local_queue();
        let (third,third_events,last)=Client::local_queue();
        let worker=left.inspect(|a|{ a.chat.client=Some(second); a.chat.explicit=true; Address::at(a,&a.chat) });
        let extra=right.inspect(|a|{
            a.chat.client=Some(third);
            a.chat.explicit=true;
            let addr=Address::at(a,&a.chat);
            assert!(a.create_slot());
            a.chat.client=Some(first);
            addr
        });
        let job=menu::launch(start(right,left),Worker::Parallel(worker,extra),false,None,true).unwrap();
        assert!(origin().is_some());
        done(right,&first_events,"第一条");
        tick(right.hwnd);
        assert!(peer().is_some() && last().is_some());
        if outcome=="oversize" {
            let answer="长".repeat(chat::MAX_HANDOFF/3+1);
            for event in [Event::Running,Event::Text(answer.clone()),Event::FinalText(answer),Event::Done] { second_events.send(event).unwrap(); }
        } else { second_events.send(Event::Failed("断开".into())).unwrap(); }
        left.inspect(|a|{ a.poll(a.hwnd); });
        tick(right.hwnd);
        assert!(job.borrow().state==State::Parallel && origin().is_none());
        done(right,&third_events,if outcome=="both_failed" { "" } else { "有效回复" });
        for _ in 0..3 { tick(right.hwnd); }
        assert!(origin().is_none());
        if outcome=="both_failed" {
            assert!(job.borrow().state==State::Ended && job.borrow().failure.is_some());
            right.inspect(|a|{
                assert!(a.chat.relay.status().unwrap().contains("两份回复均未交付"));
                assert!(a.chat.relay.interruption(a.chat.key).is_none());
            });
        } else {
            assert!(job.borrow().state==State::Partial);
            right.inspect(|a|assert_eq!(activity(a)[0],1));
            if outcome=="oversize" {
                let j=job.borrow();
                assert!(j.decision_hint().contains("64 KB"));
                assert!(matches!(j.branch(worker.key),Some(Branch::Done(text)) if text.len()>chat::MAX_HANDOFF));
                assert!(!j.fits(None) && !j.fits(Some(0)) && j.fits(Some(1)));
            }
            if matches!(outcome,"confirm"|"oversize") {
                assert!(parallel::use_one(&job,0).is_err());
                parallel::use_one(&job,1).unwrap();
                tick(right.hwnd);
                let report=origin().unwrap();
                assert!(report.contains("有效回复") && !report.contains("长长长"));
                done(right,&first_events,"结束");
            } else { questions::cancel(&job).unwrap(); }
        }
        assert!(parallel::use_one(&job,1).is_err());
        right.inspect(|a|assert_eq!(activity(a)[0],0));
        tick(right.hwnd);
        assert!(origin().is_none() && peer().is_none() && last().is_none());
    }
}

#[test]
fn free_chain_reserves_exact_chats_across_pause_and_returns_only_peer_replies() {
    let (_window,left,right)=setup();
    let (first,first_events,origin)=Client::local_queue();
    let (second,second_events,peer)=Client::local_queue();
    let (third,third_events,last)=Client::local_queue();
    let (decoy,_idle,other)=Client::local_queue();
    let worker=left.inspect(|a|{
        a.chat.client=Some(second);
        a.chat.marks.name="同名".into();
        let target=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(decoy);
        a.chat.marks.name="同名".into();
        target
    });
    let extra=right.inspect(|a|{
        a.chat.client=Some(third);
        a.chat.explicit=true;
        let target=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(first);
        target
    });
    let request=start(right,left);
    for duplicate in [worker,request.source] {
        assert!(menu::launch(request.clone(),Worker::Chain(worker,duplicate),false,None,true).is_err());
    }
    assert!(origin().is_none());
    let job=menu::launch(request,Worker::Chain(worker,extra),false,None,true).unwrap();
    assert_eq!(origin().as_deref(),Some("只核对代号"));
    done(right,&first_events,"发起端正文");
    tick(right.hwnd);
    assert!(peer().unwrap().contains("发起端正文"));
    power(PBT_APMSUSPEND);
    done(left,&second_events,"RECHECK\n第二条正文");
    tick(right.hwnd);
    assert!(last().is_none() && job.borrow().paused);
    right.inspect(|a|assert!(a.chat.relay.status().unwrap().contains("暂停")));
    { let mut j=job.borrow_mut(); j.epoch=POWER_EPOCH.get(); j.paused=false; }
    for _ in 0..3 { tick(right.hwnd); }
    let text=last().unwrap();
    assert!(text.contains("发起端正文") && text.contains("RECHECK\n第二条正文") && !text.contains("复核者"));
    done(right,&third_events,"第三条正文");
    tick(right.hwnd);
    let result=origin().unwrap();
    assert!(!result.contains("发起端正文") && result.contains("第二条正文") && result.contains("第三条正文"));
    done(right,&first_events,"完成");
    tick(right.hwnd);
    assert!(job.borrow().state==State::Ended && origin().is_none() && last().is_none() && peer().is_none() && other().is_none());
}

#[test]
fn three_chat_menu_dispatches_only_on_confirmation_and_stale_links_do_not_switch() {
    let (_window,left,right)=setup();
    let (first,first_events,origin)=Client::local_queue();
    let (second,second_events,peer)=Client::local_queue();
    let (third,third_events,last)=Client::local_queue();
    left.inspect(|a|{
        a.chat.client=Some(second);
        a.chat.explicit=true;
        assert!(a.create_slot());
        a.chat.explicit=true;
        a.chat.client=Some(third);
    });
    right.inspect(|a|{ a.chat.client=Some(first); a.draft.replace("三方接力"); });
    left.draw();
    right.draw();
    let select=|index:i32|{
        let frame=unsafe { GetAncestor(right.hwnd,GA_ROOT) };
        let menu=unsafe { FindWindowExW(Some(frame),None,w!("DecklineProjectMenu"),windows::core::PCWSTR::null()).unwrap() };
        let y=((61+index*32) as f32*unsafe { GetDpiForWindow(menu) } as f32/96.).round() as i32;
        unsafe { SendMessageW(menu,WM_LBUTTONDOWN,None,Some(LPARAM(((y<<16)|35) as isize))); }
    };
    open(right.hwnd);
    select(2); // 多方讨论
    select(4); // 手动指定第一位
    select(0);
    assert!(origin().is_none() && peer().is_none() && last().is_none());
    select(3);
    assert_eq!(origin().as_deref(),Some("三方接力"));
    done(right,&first_events,"初始回复");
    tick(right.hwnd);
    assert!(peer().is_some() && last().is_none());
    done(left,&second_events,"第二条");
    tick(right.hwnd);
    assert!(last().is_some());
    third_events.send(Event::Failed("失败".into())).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    let stopped=left.inspect(|a|a.chat.key);
    left.inspect(|a|a.select_slot(0));
    open(right.hwnd);
    select(1);
    left.inspect(|a|{
        assert_eq!(a.chat.key,stopped);
        a.chat.turn=next_key();
        a.select_slot(0);
    });
    open(right.hwnd);
    select(1);
    left.inspect(|a|assert_ne!(a.chat.key,stopped));
    right.inspect(|a|assert!(a.info.contains("新一轮")));
    assert!(origin().is_none() && peer().is_none() && last().is_none());
}

#[test]
fn third_session_failure_on_the_origin_pane_is_visible_and_never_resends() {
    let (_window,left,right)=setup();
    let (first,first_events,origin)=Client::local_queue();
    let (second,second_events,peer)=Client::local_queue();
    let (third,third_events,last)=Client::local_queue();
    let worker=left.inspect(|a|{ a.chat.explicit=true; a.chat.client=Some(second); Address::at(a,&a.chat) });
    let extra=right.inspect(|a|{
        a.chat.client=Some(third);
        a.chat.explicit=true;
        let target=Address::at(a,&a.chat);
        a.draft.replace("我的草稿");
        assert!(a.create_slot());
        a.chat.client=Some(first);
        target
    });
    let request=start(right,left);
    assert!(menu::launch(request.clone(),Worker::Chain(worker,extra),false,None,true).is_err());
    assert!(origin().is_none());
    right.inspect(|a|a.slot_mut(0).draft.clear());
    let job=menu::launch(request,Worker::Chain(worker,extra),false,None,true).unwrap();
    assert!(origin().is_some());
    done(right,&first_events,"第一条");
    tick(right.hwnd);
    assert!(peer().is_some());
    done(left,&second_events,"第二条");
    tick(right.hwnd);
    assert!(last().is_some());
    third_events.send(Event::Failed("连接中断".into())).unwrap();
    right.inspect(|a|{
        a.poll(a.hwnd);
        assert_eq!(a.chat.outcome,Some(Change::Failed));
        assert!(a.chat.relay.status().unwrap().contains("未交付"));
        a.draw(a.hwnd).unwrap();
        assert_eq!(a.peer_hit(660.,300.,600.,284.).unwrap().1,extra.key);
    });
    visit_peer(right.hwnd,extra.key);
    right.inspect(|a|assert_eq!(a.chat.key,extra.key));
    tick(right.hwnd);
    assert!(job.borrow().failure.is_some() && last().is_none() && origin().is_none());
}

#[test]
fn exact_sessions_receive_once_after_switching_tabs_and_projects() {
    let (_window,left,right)=setup();
    let (origin,sent,first)=Client::local_queue();
    let (selected,reply,second)=Client::local_queue();
    let (decoy,_spare,other)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(origin));
    let worker=left.inspect(|a|{
        a.chat.client=Some(selected);
        a.chat.marks.name="同名".into();
        let chosen=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(decoy);
        a.chat.marks.name="同名".into();
        a.draft.replace("其他草稿");
        chosen
    });
    let start=start(right,left);
    let job=menu::begin(start.clone(),Worker::Existing(worker),false).unwrap();
    assert!(menu::begin(start,Worker::Existing(worker),false).is_err());
    assert!(first().unwrap().contains("只核对代号") && first().is_none());
    right.inspect(|a|{
        a.draft.replace("发起人新草稿");
        assert!(a.create_slot());
        a.draft.replace("其他对话");
    });
    let path=current().unwrap().dir.join("src");
    activate(&path).unwrap();
    done(right,&sent,"第一步结果");
    tick(right.hwnd);
    tick(right.hwnd);
    assert!(second().unwrap().contains("第一步结果") && second().is_none() && other().is_none());
    left.inspect(|a|{
        assert_eq!(a.draft.text(),"其他草稿");
        assert!(a.slot(0).busy && !a.chat.busy);
        assert!(a.reader.history.questions.is_empty());
    });
    done(left,&reply,"确切执行结果");
    tick(right.hwnd);
    let report=first().unwrap();
    assert!(report.contains("确切执行结果") && !report.contains("草稿"));
    assert!(first().is_none() && other().is_none());
    done(right,&sent,"汇总完成");
    tick(right.hwnd);
    assert_eq!(current().unwrap().dir,path);
    assert!(job.borrow().state==State::Ended);
    right.inspect(|a|{
        assert_eq!(a.draft.text(),"其他对话");
        assert!(a.slot(0).unread && !a.chat.unread);
        assert_eq!(a.slot(0).draft,"发起人新草稿");
        assert_eq!(a.slot(0).last_reply.as_deref(),Some("汇总完成"));
    });
    left.inspect(|a|assert!(!a.slot(0).unread));
}

#[test]
fn two_simultaneous_tasks_return_in_reverse_order_without_crossing() {
    let (_window,left,right)=setup();
    let (s1,emit1,in1)=Client::local_queue();
    let (s2,emit2,in2)=Client::local_queue();
    let (t1,answer1,out1)=Client::local_queue();
    let (t2,answer2,out2)=Client::local_queue();
    let a=left.inspect(|a|{ a.chat.client=Some(t1); Address::at(a,&a.chat) });
    right.inspect(|a|a.chat.client=Some(s1));
    let first=menu::begin(start(right,left),Worker::Existing(a),false).unwrap();
    let b=left.inspect(|a|{
        assert!(a.create_slot());
        a.chat.client=Some(t2);
        Address::at(a,&a.chat)
    });
    right.inspect(|a|{
        assert!(a.create_slot());
        a.chat.client=Some(s2);
    });
    assert!(menu::begin(start(right,left),Worker::Existing(a),false).is_err());
    let second=menu::begin(start(right,left),Worker::Existing(b),false).unwrap();
    assert!(in1().is_some() && in2().is_some());
    done(right,&emit2,"乙分析");
    done(right,&emit1,"甲分析");
    tick(right.hwnd);
    assert!(out1().unwrap().contains("甲分析") && out2().unwrap().contains("乙分析"));
    done(left,&answer2,"乙代号");
    tick(right.hwnd);
    let report2=in2().unwrap();
    assert!(report2.contains("乙代号") && !report2.contains("甲") && in1().is_none());
    done(right,&emit2,"乙汇总");
    done(left,&answer1,"甲代号");
    tick(right.hwnd);
    let report1=in1().unwrap();
    assert!(report1.contains("甲代号") && !report1.contains("乙") && in2().is_none());
    done(right,&emit1,"甲汇总");
    tick(right.hwnd);
    assert!(first.borrow().state==State::Ended && second.borrow().state==State::Ended);
    assert!(in1().is_none() && in2().is_none() && out1().is_none() && out2().is_none());
}

#[test]
fn sleep_pause_cancel_and_recovery_never_repeat_or_redirect_a_delivery() {
    let (_window,left,right)=setup();
    let (one,sent,first)=Client::local_queue();
    let (two,_reply,second)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(one));
    let target=left.inspect(|a|{ a.chat.client=Some(two); Address::at(a,&a.chat) });
    let job=menu::begin(start(right,left),Worker::Existing(target),false).unwrap();
    assert!(first().is_some());
    drive(&job,Instant::now()+Duration::from_secs(31));
    assert!(job.borrow().warned && first().is_none());
    power(PBT_APMSUSPEND);
    done(right,&sent,"完成");
    tick(right.hwnd);
    assert!(job.borrow().paused && second().is_none());
    right.inspect(|a|{
        let saved=Ticket::load(&Json::parse(&a.chat.relay.snapshot()).unwrap());
        assert!(!saved.live() && saved.lines().last().unwrap().contains("未自动重发"));
        a.chat.relay.cancel();
    });
    tick(right.hwnd);
    assert!(second().is_none() && first().is_none());
}

#[test]
#[ignore="用本次构建的工作台客户端验证本机管道，固定样本，不启动模型"]
fn dispatch_binary_starts_immediately_and_returns_only_after_the_owner_turn() {
    use crate::dispatch::{Endpoint,Turn};
    use std::os::windows::process::CommandExt;
    let exe=std::env::var_os("DECKLINE_DISPATCH_TEST_EXE").unwrap();
    let (_window,left,right)=setup();
    let endpoint=Endpoint::new().unwrap();
    let (owner,events,first)=Client::local_queue();
    let (nonce,dir)=right.inspect(|a|{
        a.chat.client=Some(owner);
        a.draft.replace("检查文件");
        a.submit(a.hwnd);
        assert!(first().is_some());
        let mut text="请另外两位核对".into();
        let order=Turn::begin(&mut text,&a.directory,Some(&endpoint)).unwrap();
        a.bind_dispatch(Some(order));
        (text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap().to_string(),a.directory.clone())
    });
    let mut cmd=std::process::Command::new(exe);
    Endpoint::configure(&mut cmd,Some(&endpoint));
    cmd.current_dir(dir).creation_flags(0x08000000).args(["--dispatch",&nonce,"parallel","Claude,Gemini","检查接口\n只读"]);
    let out=cmd.output().unwrap();
    assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
    assert!(!cmd.output().unwrap().status.success());
    right.inspect(|a|{
        a.poll(a.hwnd);
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.tasks.pending().is_none() && a.chat.busy && a.chat.relay.live());
    });
    left.inspect(|a|assert_eq!(a.sessions.others.len(),2));
    done(right,&events,"等工作台回传");
    right.inspect(|a|{
        let shared=a.chat.relay.job.as_ref().unwrap();
        assert!(shared.borrow().state==State::Parallel && shared.borrow().ordered);
        assert_eq!(shared.borrow().question,"检查接口\n只读");
        a.chat.relay.cancel();
    });
    left.inspect(|a|assert_eq!(a.sessions.others.len(),2));
}

#[test]
fn dispatch_both_orders_keep_roles_and_return_every_reply_in_request_order() {
    for mode in ["parallel","chain"] {
        let (_window,left,right)=setup();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|{
            a.chat.client=Some(owner);
            a.draft.replace("让 Gemini 和 Claude 讨论");
            a.submit(a.hwnd);
        });
        let text=first().unwrap();
        let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
        done(right,&events,&format!("DECKLINE_DISPATCH {nonce} {mode} Gemini,Claude\n讨论这个方案"));
        right.draw();
        let job=right.inspect(|a|{
            assert!(a.chat.tasks.pending().is_none());
            a.chat.relay.job.clone().unwrap()
        });
        left.inspect(|a|{
            assert!(a.sessions.others.iter().all(|c|c.access==Permission::Full && !c.busy));
            assert_eq!(a.sessions.others.iter().map(|c|c.agent()).collect::<Vec<_>>(),["Gemini","Claude"]);
        });
        // 用已绑定的收件人模拟完成事件，不调用真实模型。
        {
            let mut j=job.borrow_mut();
            if mode=="parallel" {
                let pending=||Branch::Pending { since:Instant::now(),accepted:true,warned:false };
                assert!(j.state==State::Parallel);
                j.parallel=Some([pending(),pending()]);
                for (i,answer) in [(2,"第二份"),(1,"第一份")] {
                    let p=j.people[i];
                    assert!(j.finish(p.key,p.turn,true,Some(answer)));
                }
            } else {
                for (i,answer) in [(1,"第一份"),(2,"第二份")] {
                    assert_eq!(j.current().agent,j.people[i].agent);
                    assert_eq!(j.message(false).contains("第一份"),i==2);
                    j.sent(0);
                    let p=j.people[i];
                    assert!(j.finish(p.key,p.turn,true,Some(answer)));
                }
            }
        }
        if mode=="parallel" { tick(right.hwnd); }
        tick(right.hwnd);
        let report=first().unwrap();
        assert!(report.find("第一份").unwrap()<report.find("第二份").unwrap());
        assert_eq!(report.matches("第一份").count(),1);
        done(right,&events,"汇总");
        assert!(job.borrow().delivered && first().is_none());
    }
}

#[test]
fn follow_button_reopens_archived_worker_and_refuses_a_draft_or_takeover() {
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    let (worker,reply,second)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(owner));
    let job=menu::launch(start(right,left),Worker::Invite(menu::Invite::One("Codex")),false,None,true).unwrap();
    left.inspect(|a|a.sessions.others[0].client=Some(worker));
    first().unwrap();
    done(right,&events,"发起");
    tick(right.hwnd);
    second().unwrap();
    done(left,&reply,"原答复");
    tick(right.hwnd);
    first().unwrap();
    done(right,&events,"汇总");
    let peer=job.borrow().people[1];
    let ask=start(right,left);
    left.inspect(|a|{
        assert!(a.slot(1).marks.archived);
        a.slot_mut(1).draft="未发送".into();
    });
    assert!(menu::follow(ask.clone(),&job,peer).is_err());
    left.inspect(|a|a.slot_mut(1).draft.clear());
    let next=menu::follow(ask,&job,peer).unwrap();
    assert_eq!(second().as_deref(),Some("只核对代号"));
    assert_eq!(next.borrow().people[1].key,peer.key);
    done(left,&reply,"再答");
    tick(right.hwnd);
    first().unwrap();
    done(right,&events,"汇总");
    let ask=start(right,left);
    left.inspect(|a|a.slot_mut(1).relay.manual());
    assert!(menu::follow(ask,&next,next.borrow().people[1]).is_err());
}

#[test]
fn ordered_followups_reuse_only_their_worker_and_restart_keeps_all_receipts() {
    let saved={
        let (_window,left,right)=setup();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|a.chat.client=Some(owner));
        let mut previous=String::new();
        let mut worker=None;
        for (i,(request,expected)) in [
            ("请让 Codex 分析",1),("继续让 Codex 追问",1),("继续让 Codex 追问",1),("继续让 Codex 追问",1),
            ("继续让 Codex 追问",2),("继续让 Codex 独立评审",3),("让 Codex 做新任务",4)
        ].into_iter().enumerate() {
            right.inspect(|a|{ a.draft.replace(request); a.submit(a.hwnd); });
            let prompt=first().unwrap();
            let nonce=prompt.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
            let follow=if i==0 {String::new()} else {format!(" follow {previous}")};
            done(right,&events,&format!("DECKLINE_DISPATCH {nonce} one Codex{follow}\n处理第{i}项"));
            previous=right.inspect(|a|a.chat.relay.job.as_ref().unwrap().borrow().id.clone());
            left.inspect(|a|{
                assert_eq!(a.sessions.others.len(),expected,"{i}");
                assert_eq!(a.header_layout(900.).count,1);
                a.cycle(false);
                assert_eq!(a.sessions.active,0);
                let c=a.sessions.others.last_mut().unwrap();
                if c.client.is_none() {
                    let (client,reply,read)=Client::local_queue();
                    c.client=Some(client);
                    worker=Some((reply,read));
                }
            });
            tick(right.hwnd);
            let (reply,read)=worker.as_ref().unwrap();
            let text=read().unwrap();
            assert_eq!(text.contains("原答复"),i==4);
            done(left,reply,&format!("原答复{i}"));
            tick(right.hwnd);
            assert!(first().unwrap().contains(&format!("原答复{i}")));
            done(right,&events,"汇总完成");
            left.inspect(|a|assert!(a.sessions.others.iter().all(|c|c.marks.archived && c.relay.background())));
        }
        right.inspect(|a|assert_eq!(a.reader.receipts.len(),7));
        Json::parse(&restore::snapshot().unwrap()).unwrap()
    };
    let (_window,left,right)=setup();
    restore::restore(&saved).unwrap();
    let key=right.inspect(|a|{
        assert_eq!(a.chat.relay.history.len(),7);
        assert_eq!(a.reader.receipts.len(),7);
        assert_eq!(a.chat.relay.history[1].borrow().answers[0].text,"原答复1");
        assert!(!a.chat.relay.live() && !a.chat.busy);
        a.chat.key
    });
    visit_history(right.hwnd,key,1,0);
    left.inspect(|a|{
        assert!(a.chat.relay.background() && a.chat.marks.archived && !a.chat.busy);
        assert_eq!(a.chat.number,2);
        let (client,_events,read)=Client::local_queue();
        a.chat.client=Some(client);
        a.draft.replace("我来接手");
        a.submit(a.hwnd);
        assert_eq!(read().as_deref(),Some("我来接手"));
        assert!(!a.chat.relay.background() && !a.chat.marks.archived);
    });
}

#[test]
fn cancelled_dispatch_archives_on_view_and_never_restarts() {
    let saved={
        let (_window,left,right)=setup();
        let job=menu::reserve(start(right,left),Worker::Invite(menu::Invite::One("Codex")),false,None,true).unwrap();
        questions::cancel(&job).unwrap();
        left.inspect(|a|assert!(!a.sessions.others[0].marks.archived));
        Json::parse(&restore::snapshot().unwrap()).unwrap()
    };
    let (_window,left,right)=setup();
    restore::restore(&saved).unwrap();
    let key=right.inspect(|a|a.chat.key);
    left.inspect(|a|assert!(a.sessions.others.iter().all(|c|!c.busy && !c.relay.live())));
    visit_history(right.hwnd,key,0,0);
    left.inspect(|a|assert!(a.chat.relay.background() && a.chat.marks.archived && !a.chat.busy));
}

#[test]
fn dispatch_returns_once_and_never_uses_a_new_draft() {
    for decision in ["send","wrong_nonce","stale","cancel","oversize"] {
        let (_window,left,right)=setup();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|{
            a.chat.client=Some(owner);
            a.draft.replace("让 Codex 看看这个方案，再汇总给我");
            a.submit(a.hwnd);
            a.draft.replace("这条草稿绝不能发出");
        });
        let text=first().unwrap();
        let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
        if decision=="stale" { right.inspect(|a|a.chat.turn=next_key()); }
        let nonce=if decision=="wrong_nonce" { "wrong" } else { nonce };
        done(right,&events,&format!("DECKLINE_DISPATCH {nonce} one Codex\n仅检查方案里的接口"));
        right.draw();
        right.inspect(|a|{
            assert!(a.chat.tasks.pending().is_none());
            assert_eq!(a.draft.text(),"这条草稿绝不能发出");
        });
        if matches!(decision,"stale"|"wrong_nonce") {
            tick(right.hwnd);
            left.inspect(|a|assert!(a.sessions.others.is_empty()));
            continue
        }
        let (worker,reply,second)=Client::local_queue();
        left.inspect(|a|{
            assert_eq!(a.sessions.others.len(),1);
            a.sessions.others[0].client=Some(worker);
        });
        right.draw();
        right.inspect(|a|{
            assert!(a.card_height()>0.);
            a.click_card(600.,400.,if decision=="cancel" {550.} else {470.},346.);
        });
        tick(right.hwnd);
        assert!(second().is_none());
        if decision=="cancel" { continue }
        right.draw();
        right.inspect(|a|a.click_card(600.,400.,470.,346.));
        tick(right.hwnd);
        let sent=second().unwrap();
        assert!(sent.starts_with("仅检查方案里的接口") && !sent.contains("这条草稿") && !sent.contains("DECKLINE_DISPATCH"));
        if decision=="oversize" {
            let answer="a".repeat(chat::MAX_HANDOFF+1);
            for event in [Event::Running,Event::Text(answer.clone()),Event::FinalText(answer.clone()),Event::Done] { reply.send(event).unwrap(); }
            left.inspect(|a|a.poll(a.hwnd));
            tick(right.hwnd);
            right.draw();
            right.inspect(|a|{
                assert!(a.chat.relay.status().unwrap().contains("64 KB"));
                assert_eq!(a.chat.relay.history[0].borrow().answers[0].text,answer);
                a.click_card(600.,400.,545.,375.);
                assert!(a.reader.overlay_open());
                assert_eq!(a.draft.text(),"这条草稿绝不能发出");
            });
            assert!(first().is_none() && second().is_none());
            continue
        }
        done(left,&reply,&format!("DECKLINE_DISPATCH {nonce} one Gemini\n不可嵌套"));
        right.draw();
        right.inspect(|a|{
            a.click_card(600.,400.,545.,375.);
            assert!(a.reader.overlay_open());
            a.reader.close_overlay();
        });
        tick(right.hwnd);
        let report=first().unwrap();
        assert!(report.contains("不可嵌套") && report.contains("请汇总") && !report.contains("这条草稿"));
        done(right,&events,"已经汇总");
        tick(right.hwnd);
        assert!(first().is_none() && second().is_none());
        right.inspect(|a|assert_eq!(a.draft.text(),"这条草稿绝不能发出"));
        left.inspect(|a|assert!(a.sessions.others[0].marks.archived));
    }
}

#[test]
fn preset_preserves_the_existing_owner_and_both_drafts() {
    let (_window,left,right)=setup();
    right.inspect(|a|a.chat.access=Permission::Full);
    left.inspect(|a|{ a.chat.busy=true; a.draft.replace("另一栏草稿"); });
    let s=start(right,left);
    let original=s.source;
    left.inspect(|a|{
        let rows=menu::choices(a,&s);
        assert_eq!(rows.len(),3);
        assert!(rows.iter().all(|group|group.children.iter().any(|r|r.command.is_some())));
        assert_eq!(rows[2].children.iter().filter(|r|r.command.is_some()).count(),3);
    });
    let job=menu::reserve(s,Worker::New("Codex"),true,None,false).unwrap();
    right.inspect(|a|{
        let old=a.slot(original.locate(a).unwrap());
        assert!(old.access==Permission::Full && old.relay.live() && a.slot_draft(old));
        assert_eq!(a.chat.key,original.key);
        assert_eq!(a.chat.relay.stages(),Some((1,4)));
        a.draw(a.hwnd).unwrap();
    });
    left.inspect(|a|{
        assert_eq!(a.draft.text(),"另一栏草稿");
        assert!(a.chat.busy && a.sessions.others.len()==2);
        assert!(a.sessions.others.iter().all(|c|c.relay.dedicated && c.access==Permission::Full && c.relay.live()));
        assert_eq!(job.borrow().people[2].agent,"Claude");
        a.chat.busy=false;
    });
    questions::cancel(&job).unwrap();
    left.inspect(|a|assert!(a.sessions.others.iter().all(|c|!c.marks.archived)));
}

#[test]
fn only_visited_workers_keep_a_preview_and_drafts_block_archival() {
    for action in ["archive","draft","open","pin","unread","failed"] {
        let (_window,left,right)=setup();
        let (owner,sent,first)=Client::local_queue();
        let (worker,reply,second)=Client::local_queue();
        right.inspect(|a|a.chat.client=Some(owner));
        let job=menu::launch(start(right,left),Worker::Invite(menu::Invite::One("Codex")),false,None,true).unwrap();
        left.inspect(|a|a.sessions.others[0].client=Some(worker));
        assert!(first().is_some());
        done(right,&sent,"发起");
        tick(right.hwnd);
        assert!(second().is_some());
        done(left,&reply,"答复");
        tick(right.hwnd);
        assert!(first().unwrap().contains("答复"));
        left.inspect(|a|match action {
            "draft"=>a.sessions.others[0].draft="工作草稿".into(),
            "open"=>{ a.select_slot(1); a.select_slot(0); }
            "pin"=>a.sessions.others[0].marks.pinned=true,
            "unread"=>a.sessions.others[0].unread=true,
            _=>{}
        });
        done(right,&sent,if action=="failed" { "" } else { "收到了" });
        assert!(job.borrow().state==State::Ended);
        left.inspect(|a|{
            assert_eq!(a.sessions.others[0].marks.archived,matches!(action,"archive"|"open"),"{action}");
            assert!(!a.chat.marks.archived);
            assert_eq!(a.header_layout(900.).count,if action=="open" { 2 } else { 1 });
            if action=="open" {
                a.close_slot(1);
                assert_eq!(a.header_layout(900.).count,1);
                assert!(a.slot(1).relay.background());
            }
        });
    }
}

#[test]
fn both_discussion_routes_create_full_access_peers_and_keep_the_active_draft() {
    for mode in [menu::Invite::Parallel,menu::Invite::Chain] {
        let (_window,left,right)=setup();
        left.inspect(|a|a.draft.replace("不要覆盖"));
        let job=menu::reserve(start(right,left),Worker::Invite(mode),false,None,true).unwrap();
        assert_eq!(job.borrow().parallel.is_some(),matches!(mode,menu::Invite::Parallel));
        left.inspect(|a|{
            assert_eq!(a.draft.text(),"不要覆盖");
            assert_eq!(a.sessions.others.iter().map(|c|c.agent()).collect::<Vec<_>>(),["Claude","Gemini"]);
            assert!(a.sessions.others.iter().all(|c|c.relay.dedicated && c.access==Permission::Full && !c.busy));
        });
    }
}

#[test]
fn changed_draft_or_target_rejects_the_original_menu_selection() {
    let (_window,left,right)=setup();
    let target=left.inspect(|a|Address::at(a,&a.chat));
    let start=start(right,left);
    left.inspect(|a|a.draft.replace("不要覆盖"));
    assert!(menu::begin(start.clone(),Worker::Existing(target),false).is_err());
    left.inspect(|a|{ a.draft.clear(); a.chat.key=next_key(); });
    assert!(menu::begin(start.clone(),Worker::Existing(target),false).is_err());
    right.inspect(|a|a.draft.replace("改变了"));
    assert!(menu::begin(start,Worker::New("Claude"),false).is_err());
    right.inspect(|a|assert!(!a.chat.busy && a.chat.client.is_none()));
}

#[test]
fn authoritative_empty_and_oversize_output_have_distinct_outcomes() {
    let (_window,left,right)=setup();
    let (worker,reply,inbox)=Client::local_queue();
    let target=left.inspect(|a|{ a.chat.client=Some(worker); Address::at(a,&a.chat) });
    for answer in [String::new(),"长".repeat(chat::MAX_HANDOFF)] {
        let (one,sent,first)=Client::local_queue();
        right.inspect(|a|{ a.chat.unread=false; a.chat.client=Some(one); });
        let selected=left.inspect(|a|{ a.chat.unread=false; Address::at(a,&a.chat) });
        assert_eq!(target.key,selected.key);
        let job=menu::begin(start(right,left),Worker::Existing(selected),false).unwrap();
        first().unwrap();
        done(right,&sent,"计划");
        tick(right.hwnd);
        assert!(inbox().is_some());
        for e in [Event::Running,Event::Text(answer.clone()),Event::FinalText(answer.clone()),Event::Done] { reply.send(e).unwrap(); }
        left.inspect(|a|a.poll(a.hwnd));
        tick(right.hwnd);
        assert!(job.borrow().failure.is_some() && first().is_none());
        let reason=job.borrow().failure.unwrap();
        if answer.is_empty() { assert!(reason.contains("空"),"{reason}"); }
        else {
            assert!(reason.contains("64 KB") && !reason.contains("中断"),"{reason}");
            left.inspect(|a|assert!(a.chat.complete && a.chat.last_reply.as_ref()==Some(&answer)));
            right.inspect(|a|assert_eq!(a.request_target(),Some(target.key)));
        }
        left.inspect(|a|assert_eq!(a.chat.outcome,Some(Change::Partial)));
        right.inspect(|a|assert_eq!(a.chat.outcome,Some(Change::Failed)));
    }
}

#[test]
fn disconnected_while_listing_ends_the_relay_and_restores_the_input() {
    let (_window,left,right)=setup();
    let (one,_sent,first)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(one));
    let job=menu::begin(start(right,left),Worker::New("Codex"),false).unwrap();
    assert!(first().is_some());
    drop(first);
    right.inspect(|a|{
        a.browse(a.hwnd,None);
        assert!(!a.chat.busy && !a.chat.relay.live());
        assert_eq!(a.draft.text(),"只核对代号");
    });
    tick(right.hwnd);
    assert!(job.borrow().failure.is_some());
    left.inspect(|a|assert!(a.sessions.others.iter().all(|c|!c.relay.live() && c.client.is_none())));
}

#[test]
fn source_remains_reserved_when_not_visible_and_manual_sends_are_not_queued() {
    let (_window,left,right)=setup();
    let (one,sent,first)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(one));
    let job=menu::begin(start(right,left),Worker::New("Codex"),false).unwrap();
    assert!(first().is_some());
    right.inspect(|a|{
        a.draft.replace("不介入接力");
        a.toggle_queue();
        assert!(!a.chat.queued());
    });
    done(right,&sent,"计划");
    right.inspect(|a|{
        a.submit(a.hwnd);
        assert_eq!(a.draft.text(),"不介入接力");
        assert!(first().is_none());
    });
    job.borrow_mut().paused=true;
    tick(right.hwnd);
    assert!(job.borrow().state==State::Ready);
    let (worker,_answer,inbox)=Client::local_queue();
    left.inspect(|a|a.sessions.others[0].client=Some(worker));
    job.borrow_mut().paused=false;
    tick(right.hwnd);
    assert!(inbox().unwrap().contains("计划") && inbox().is_none());
}

#[test]
fn only_reviewer_can_request_one_revision_and_report_returns_to_the_owner() {
    let addresses=["Gemini","Codex","Claude"].into_iter().enumerate().map(|(n,agent)|Address {number:1,mode:"只读",side:usize::from(n==0),pane:HWND::default(),key:n as u64+1,turn:0,agent}).collect();
    let mut j=Job::new("LOCAL".into(),addresses,"核对".into());
    for (n,(target,step)) in [(1,Step::Plan),(2,Step::Work),(3,Step::Review),(2,Step::Revise),(1,Step::Report)].into_iter().enumerate() {
        assert_eq!(j.current().key,target);
        assert_eq!(j.step,step);
        let turn=n as u64+1;
        j.sent(turn);
        assert!(!j.finish(target,turn+9,true,Some("迟到")));
        j.accept(target,turn);
        assert!(j.state==State::Received);
        assert_eq!(j.finish(target,turn,true,Some("RECHECK")),step!=Step::Report);
        assert!(!j.finish(target,turn,true,Some("重复事件")));
    }
    assert!(j.state==State::Ended);
}

#[test]
fn clarification_and_user_answer_return_once_to_the_exact_worker() {
    let (_window,left,right)=setup();
    let store=restore::tests::TestStore::install();
    let (origin,sent,owner)=Client::local_queue();
    let (worker,reply,inbox)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(origin));
    let target=left.inspect(|a|{ a.chat.client=Some(worker); Address::at(a,&a.chat) });
    let job=menu::begin(start(right,left),Worker::Existing(target),false).unwrap();
    let id=job.borrow().id.clone();
    owner().unwrap();
    done(right,&sent,"计划");
    tick(right.hwnd);
    assert!(inbox().unwrap().contains(&format!("ASK_OWNER {id}-2")));
    left.inspect(|a|assert_eq!(a.chat.relay.stages(),Some((2,3))));
    done(left,&reply,&format!("ASK_OWNER {id}-2\r\n多少张？"));
    tick(right.hwnd);
    let ask=owner().unwrap();
    right.inspect(|a|assert_eq!(a.chat.relay.stages(),Some((2,3))));
    assert!(ask.contains("多少张") && ask.contains(&format!("ANSWER {id}-3")));
    done(right,&sent,&format!("ANSWER {id}-3\n十五张"));
    tick(right.hwnd);
    let back=inbox().unwrap();
    assert!(back.contains("十五张") && !back.contains("ASK_OWNER"));
    done(left,&reply,&format!("ASK_USER {id}-4\n叫什么？"));
    tick(right.hwnd);
    assert!(owner().is_none() && inbox().is_none());
    left.inspect(|a|{
        assert_eq!(activity(a),[1,0,0]);
        a.draft.replace("私下草稿");
        a.click_bar(40.,900.);
        let key=a.chat.tasks.current_key().unwrap();
        for bad in ["  ",&"长".repeat(2001)] {
            assert!(a.decide_relay(key,Some(bad)).is_err());
        }
        a.answer.replace("墨竹");
        a.reply(false);
        assert!(a.decide_relay(key,Some("迟到")).is_err());
        assert_eq!(activity(a),[0,0,0]);
        assert_eq!(a.draft.text(),"私下草稿");
    });
    tick(right.hwnd);
    assert!(inbox().is_none());
    wait_for_save(right,&job);
    let data=store.read();
    assert!(matches!(data.get("desks").arr()[0].get("panes").arr()[0].arr()[0].get("waiting"),Json::Null));
    tick(right.hwnd);
    let msg=inbox().unwrap();
    assert!(msg.contains("十五张") && msg.contains("墨竹") && !msg.contains("私下草稿"));
    assert!(inbox().is_none() && owner().is_none());
    done(left,&reply,"执行完毕");
    tick(right.hwnd);
    assert!(owner().unwrap().contains("执行完毕"));
    done(right,&sent,"汇总交付");
    assert!(job.borrow().state==State::Ended);
}

#[test]
fn unconfirmed_technical_answer_requires_a_person_and_cancel_clears_the_original_panel() {
    let (_window,left,right)=setup();
    let (origin,sent,owner)=Client::local_queue();
    let (worker,reply,inbox)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(origin));
    let target=left.inspect(|a|{ a.chat.client=Some(worker); Address::at(a,&a.chat) });
    let job=menu::begin(start(right,left),Worker::Existing(target),false).unwrap();
    let id=job.borrow().id.clone();
    owner().unwrap();
    done(right,&sent,"计划");
    tick(right.hwnd);
    inbox().unwrap();
    done(left,&reply,&format!("ASK_OWNER {id}-2\n哪一版？"));
    tick(right.hwnd);
    owner().unwrap();
    done(right,&sent,"猜测是第三版");
    tick(right.hwnd);
    right.inspect(|a|{
        assert_eq!(activity(a),[1,0,0]);
        assert!(a.chat.tasks.items().next().unwrap().2.contains("哪一版"));
        a.click_bar(40.,900.);
        a.answer.replace("尚未回答");
        assert!(a.create_slot());
        a.draft.replace("其他对话");
    });
    questions::cancel(&job).unwrap();
    tick(right.hwnd);
    right.inspect(|a|{
        assert_eq!(activity(a),[0,0,0]);
        assert_eq!(a.draft.text(),"其他对话");
    });
    assert!(inbox().is_none() && owner().is_none() && job.borrow().state==State::Ended);
}

#[test]
fn malformed_stale_and_wrong_role_questions_stop_without_handoff() {
    for text in ["ASK_OWNER TASK-1\n不应自问","ASK_USER TASK-2\n迟到","ASK_USER TASK-1\n ","ANSWER TASK-1\n无问题"] {
        let peers=(1..=2).map(|key|Address {number:1,mode:"只读",side:usize::from(key==1),pane:HWND::default(),key,turn:0,agent:"Codex"}).collect();
        let mut j=Job::new("TASK".into(),peers,"核对".into());
        j.sent(1);
        assert!(!j.finish(1,1,true,Some(text)));
        assert!(j.state==State::Ended && j.failure.is_some());
    }
}

#[test]
fn cancelling_an_answer_takes_two_clicks_and_cannot_send_a_normal_draft() {
    let (_window,left,right)=setup();
    let (origin,sent,owner)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(origin));
    let job=menu::begin(start(right,left),Worker::New("Codex"),false).unwrap();
    let id=job.borrow().id.clone();
    owner().unwrap();
    done(right,&sent,&format!("ASK_USER {id}-1\n需要什么标签？"));
    right.inspect(|a|{
        a.draft.replace("不要发送");
        a.submit(a.hwnd);
        assert!(owner().is_none());
        a.click_bar(40.,900.);
        a.answer.replace("保留输入");
        a.cancel_relay_request();
        assert!(a.chat.relay.live() && a.answer.text()=="保留输入");
        a.chat.tasks.save_answer(&a.answer);
        a.chat.tasks.close();
        a.click_bar(40.,900.);
        a.cancel_relay_request();
        assert!(a.chat.relay.live());
        a.cancel_relay_request();
        assert!(!a.chat.relay.live() && a.draft.text()=="不要发送");
        assert_eq!(activity(a),[0,0,0]);
    });
    assert!(owner().is_none());
}

fn wait_for_save(source:Pane,job:&Shared) {
    let deadline=Instant::now()+Duration::from_secs(5);
    while job.borrow().confirming.is_some() {
        assert!(Instant::now()<deadline);
        std::thread::sleep(Duration::from_millis(5));
        tick(source.hwnd);
    }
}

#[test]
fn reopening_relay_history_keeps_task_names_and_the_complete_user_text() {
    let peers=(1..=2).map(|key|Address {number:1,mode:"只读",side:usize::from(key==1),pane:HWND::default(),key,turn:0,agent:"Codex"}).collect();
    let mut j=Job::new("F0AA2704".into(),peers,"核对任务\n\n〔工作台接力规则〕\n保留这段引用".into());
    j.answers.push(("用户补充".into(),"保留原话".into()));
    for step in [Step::Plan,Step::Work,Step::Clarify,Step::Review,Step::Revise,Step::Report] {
        j.step=step;
        let raw=j.message(false);
        let saved=crate::relay_text::from_history(&raw).unwrap();
        assert_eq!(saved,j.message(true));
        assert!(saved.contains(&j.question) && saved.contains("保留原话"));
        assert!(crate::relay_text::from_history(&(raw+"用户原文")).is_none());
    }
    let past=Ticket::load(&Json::parse(r#"["任务 F0AA2704   Codex → Codex → Codex"]"#).unwrap());
    assert!(j.lines()[0].contains("右栏 Codex #1 发起 · 左栏 Codex #1 执行"));
    assert!(past.lines()[0].contains("Codex 发起 · Codex 执行"));
}

#[test]
fn competing_window_prevents_duplicate_dispatch_and_returns_the_answer_draft() {
    let (_window,left,right)=setup();
    let store=restore::tests::TestStore::install();
    let (origin,sent,owner)=Client::local_queue();
    right.inspect(|a|{ a.chat.client=Some(origin); a.chat.id="owner".into(); });
    let job=menu::begin(start(right,left),Worker::New("Codex"),false).unwrap();
    let id=job.borrow().id.clone();
    owner().unwrap();
    done(right,&sent,&format!("ASK_USER {id}-1\n需要后缀吗？"));
    restore::save().unwrap();
    let key=right.inspect(|a|{
        a.click_bar(40.,900.);
        let key=a.chat.tasks.current_key().unwrap();
        a.answer.replace("保留这一份");
        a.reply(false);
        key
    });
    store.overwrite();
    wait_for_save(right,&job);
    assert!(owner().is_none());
    right.inspect(|a|{
        assert_eq!(activity(a),[1,0,0]);
        a.click_bar(40.,900.);
        assert_eq!(a.answer.text(),"保留这一份");
        assert!(a.decide_relay(key,Some("旧按钮")).is_err());
    });
}

#[test]
fn restart_partial_only_allows_explicit_return_to_the_bound_session() {
    let data={
        let (_window,left,right)=setup();
        let (first,first_events,origin)=Client::local_queue();
        let (second,second_events,peer)=Client::local_queue();
        let (third,third_events,last)=Client::local_queue();
        let worker=left.inspect(|a|{
            a.chat.client=Some(second);
            a.chat.id="one".into();
            a.chat.explicit=true;
            Address::at(a,&a.chat)
        });
        let extra=right.inspect(|a|{
            a.chat.client=Some(third);
            a.chat.id="two".into();
            a.chat.explicit=true;
            let addr=Address::at(a,&a.chat);
            assert!(a.create_slot());
            a.chat.client=Some(first);
            a.chat.id="source".into();
            addr
        });
        let job=menu::launch(start(right,left),Worker::Parallel(worker,extra),false,None,true).unwrap();
        assert!(origin().is_some());
        done(right,&first_events,"第一条");
        tick(right.hwnd);
        assert!(peer().is_some() && last().is_some());
        second_events.send(Event::Failed("断开".into())).unwrap();
        left.inspect(|a|{ a.poll(a.hwnd); });
        done(right,&third_events,"唯一有效的回复");
        tick(right.hwnd);
        assert!(job.borrow().state==State::Partial && origin().is_none());
        restore::snapshot().unwrap()
    };
    for matches in [false,true] {
        let (_window,_,_)=setup();
        let text=if matches { data.clone() } else { data.replace(r#""session":"two""#,r#""session":"decoy""#) };
        restore::restore(&Json::parse(&text).unwrap()).unwrap();
        let [_,right]=panes::visible().unwrap();
        tick(right.hwnd);
        let (first,_,origin)=Client::local_queue();
        let job=right.inspect(|a|{
            assert_eq!(a.chat.id,"source");
            assert_eq!(a.chat.relay.live(),matches);
            assert!(!a.chat.busy && a.chat.client.is_none());
            a.chat.cold=false;
            a.chat.client=Some(first);
            a.chat.relay.job.clone()
        });
        if !matches { continue }
        let job=job.unwrap();
        tick(right.hwnd);
        assert!(origin().is_none() && job.borrow().state==State::Partial);
        assert!(parallel::use_one(&job,0).is_err());
        parallel::use_one(&job,1).unwrap();
        tick(right.hwnd);
        assert!(origin().unwrap().ends_with("唯一有效的回复"));
        assert!(parallel::use_one(&job,1).is_err() && origin().is_none());
    }
}

#[test]
fn restart_restores_one_pending_answer_only_with_matching_participants() {
    let data={
        let (_window,left,right)=setup();
        let (origin,sent,owner)=Client::local_queue();
        let (worker,reply,inbox)=Client::local_queue();
        right.inspect(|a|{ a.chat.client=Some(origin); a.chat.id="owner".into(); });
        let target=left.inspect(|a|{ a.chat.client=Some(worker); a.chat.id="worker".into(); Address::at(a,&a.chat) });
        let job=menu::begin(start(right,left),Worker::Existing(target),false).unwrap();
        let id=job.borrow().id.clone();
        owner().unwrap();
        done(right,&sent,"计划");
        tick(right.hwnd);
        inbox().unwrap();
        done(left,&reply,&format!("ASK_USER {id}-2\n哪个代号？"));
        left.inspect(|a|{
            a.draft.replace("普通草稿");
            a.click_bar(40.,900.);
            a.answer.replace("半份回答");
        });
        restore::snapshot().unwrap()
    };
    for matches in [false,true] {
        let (_window,_,_)=setup();
        let text=if matches { data.clone() } else { data.replace(r#""session":"worker""#,r#""session":"other""#) };
        restore::restore(&Json::parse(&text).unwrap()).unwrap();
        let [left,right]=panes::visible().unwrap();
        tick(right.hwnd);
        right.inspect(|a|assert_eq!(a.chat.relay.live(),matches));
        left.inspect(|a|{
            assert_eq!(activity(a),[usize::from(matches),0,0]);
            assert_eq!(a.draft.text(),"普通草稿");
            assert!(!a.chat.busy && a.chat.client.is_none());
            if matches {
                a.click_bar(40.,900.);
                assert_eq!(a.answer.text(),"半份回答");
                a.reply(false);
                let job=a.chat.relay.job.as_ref().unwrap().borrow();
                assert!(job.state==State::Ready && job.current().key==a.chat.key);
                assert!(job.message(false).contains("半份回答"));
            }
        });
    }
}
