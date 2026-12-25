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
                assert!(std::iter::once(&a.chat).chain(&a.sessions.others).any(|c|c.agent()==name && c.access==Permission::Full && !c.marks.archived));
            }
        });
    }
}

#[test]
fn changed_service_or_turn_cannot_receive_a_parked_reply() {
    for replace_service in [true,false] {
        let (_window,left,right)=setup();
        left.inspect(|a|assert!(a.create_slot()));
        sample_progress(left,right);
        let state=park();
        for pane in [left,right] {
            pane.inspect(|a|for n in 0..=a.sessions.others.len() { a.slot_mut(n).relay.job=None; });
        }
        left.inspect(|a|{
            let c=a.slot_mut(0);
            if replace_service { c.id="unrelated".into(); } else { c.turn+=1; }
        });
        resume_parked(&state);
        right.inspect(|a|{
            assert!(!a.chat.relay.live());
            assert!(a.chat.relay.problem(a.chat.key).is_some());
            assert_eq!(a.chat.relay.history[0].borrow().answers[0].text,"已核对");
        });
    }
}

#[test]
fn live_host_resumes_parallel_branches_without_reissuing_them() {
    let (_window,left,right)=setup();
    left.inspect(|a|assert!(a.create_slot()));
    sample_progress(left,right);
    left.inspect(|a|a.slot_mut(0).busy=true);
    let parked=park();
    assert!(parked.contains("已核对"));
    for pane in [left,right] {
        pane.inspect(|a|for n in 0..=a.sessions.others.len() { a.slot_mut(n).relay.job=None; a.slot_mut(n).key=next_key(); });
    }
    resume_parked(&parked);
    right.inspect(|a|{
        let j=a.chat.relay.job.as_ref().unwrap().borrow();
        assert_eq!(j.id,"B18");
        assert!(matches!(j.parallel.as_ref(),Some([Branch::Done(text),Branch::Pending{accepted:true,..}]) if text=="已核对"));
    });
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
        Start { scope:crate::guard::Scope::stamp(&a.directory),source:Address::at(a,&a.chat),target:target.hwnd,draft:Rc::new(a.draft.text()),expanded:None,epoch:POWER_EPOCH.get() }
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
        assert!(attachments::pasted(&s.draft));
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
    let op=crate::operation::Operation::new(Json::parse(raw).unwrap(),true).unwrap();
    replies.send(Event::Tool(op)).unwrap();
    done(left,&replies,"测试未通过");
    tick(right.hwnd);
    assert!(first().unwrap().contains("测试未通过"));
    done(right,&events,"已汇总");
    assert!(job.borrow().state==State::Ended && job.borrow().failure.is_none());
}

// 发起会话空闲、只等成员时，工作行取成员自己的真实事件时钟，15 秒没有新进度就写明是哪位成员；
// 成员一有新事件即恢复；接力状态的点环在转动。
#[test]
fn an_idle_owner_reports_which_running_member_has_gone_quiet() {
    use crate::window::working::Work;
    use std::time::Instant;
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    let (worker,replies,second)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(owner));
    let peer=left.inspect(|a|{ a.chat.client=Some(worker); Address::at(a,&a.chat) });
    let job=menu::begin(start(right,left),Worker::Existing(peer),false).unwrap();
    assert!(first().is_some());
    done(right,&events,"请核对");
    tick(right.hwnd);
    assert!(second().is_some());
    running(left,&replies);
    let fresh=right.inspect(|a|a.work_now(Instant::now()));
    assert!(matches!(&fresh,Some(Work::Relay(_,None))),"{fresh:?}");
    assert!(fresh.unwrap().moving(),"接力进行中点环转动");
    left.inspect(|a|a.chat.work.begin(Instant::now()-Duration::from_secs(20)));
    let quiet=right.inspect(|a|a.work_now(Instant::now())).unwrap();
    let Work::Relay(_,Some((seat,gap)))=&quiet else { panic!("{quiet:?}") };
    assert!(seat.contains(&format!("#{}",peer.number)) && *gap>=20,"{seat} {gap}");
    assert!(quiet.attention() && quiet.text().contains("秒没有新进度"),"{}",quiet.text());
    // 成员有新事件后不再提示静默。
    replies.send(Event::Text("进度".into())).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    assert!(matches!(right.inspect(|a|a.work_now(Instant::now())),Some(Work::Relay(_,None))));
    done(left,&replies,"已核对");
    tick(right.hwnd);
    assert!(first().is_some());
    done(right,&events,"已汇总");
    assert!(job.borrow().state==State::Ended);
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

/// 模型真正接收本轮。
fn running(pane:Pane,emit:&mpsc::Sender<Event>) {
    emit.send(Event::Running).unwrap();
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
    let dir=std::env::temp_dir().join(format!("deckline-review-{}-{}",std::process::id(),next_key()));
    std::fs::create_dir(&dir).unwrap();
    let path=dir.join("sample.py");
    let before="def add(a, b):\n · return a - b\n";
    let after="def add(a, b):\n · return a + b\n";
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
            let restored=crate::history::History::gemini(&crate::gemini::Session::load(&saved).unwrap(),&a.directory);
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
            let h=crate::history::History::gemini(&crate::gemini::Session::load(&saved).unwrap(),&a.directory);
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
        let id=next.borrow().id.clone();
        assert_eq!(if same_side { last() } else { peer() }.unwrap(),format!("再确认这个数字{}",crate::relay_text::member_task(&id)));
        assert!(last().is_none() && peer().is_none());
        right.inspect(|a|{
            assert!(a.draft.text().is_empty());
            assert_eq!(a.reader.history.questions.len(),2);
            a.draft.replace("我还在打字");
        });
        if same_side { done(right,&third_events,"只有这一份"); } else { done(left,&second_events,"只有这一份"); }
        tick(right.hwnd);
        let response=origin().unwrap();
        // 送回发起人的汇总末尾附上工作台的排版引导。
        let response=response.strip_suffix(report_rule()).unwrap();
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
        events.send(Event::Request(request.clone(),Default::default())).unwrap();
    }
    left.inspect(|a|a.poll(a.hwnd));
    let old=right.inspect(|a|{
        a.draft.replace("保留新草稿");
        a.draw(a.hwnd).unwrap();
        let item=a.chat.relay.attention(a.chat.key).unwrap();
        assert_eq!((item.count,item.session),(2,worker.key));
        assert_eq!(item.text(),"Codex #1 · 等你确认修改 +1");
        assert_eq!(a.chat.relay.status().unwrap(),item.text());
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
    second_events.send(Event::Resolved(one.key())).unwrap();
    left.inspect(|a|{ a.poll(a.hwnd); a.select_slot(2); });
    visit_peer(right.hwnd,old);
    left.inspect(|a|assert_eq!(a.draft.text(),"备用草稿"));
    let new=right.inspect(|a|{
        let item=a.chat.relay.attention(a.chat.key).unwrap();
        assert_eq!(item.text(),"Codex #3 · 等你确认修改");
        assert_eq!((item.count,item.session),(1,extra.key));
        item.request
    });
    visit_peer(right.hwnd,new);
    left.inspect(|a|assert_eq!(a.chat.tasks.current_key(),Some(new)));
    third_events.send(Event::Resolved(two.key())).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    right.inspect(|a|assert!(a.chat.relay.attention(a.chat.key).is_none()));
    done(left,&third_events,"乙");
    done(left,&second_events,"甲");
    for _ in 0..2 { tick(right.hwnd); }
    let report=origin().unwrap();
    assert!(report.contains("Codex #1") && report.contains("Codex #3"));
    assert!(origin().is_none() && peer().is_none() && last().is_none());
    right.inspect(|a|assert_eq!(a.draft.text(),"保留新草稿"));
}

#[test]
fn parallel_bash_exit_then_final_answer_reaches_origin() {
    use crate::operation::{Operation,State as Tool};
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
    let a="甲".repeat(MAX_REPLY/3);
    let b="乙".repeat(MAX_REPLY/3);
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
    assert!(report.strip_suffix(report_rule()).unwrap().ends_with(&b) && !report.contains('甲'));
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
            let answer="长".repeat(MAX_REPLY/3+1);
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
                assert!(j.decision_hint().contains("128 KB"));
                assert!(matches!(j.branch(worker.key),Some(Branch::Done(text)) if text.len()>MAX_REPLY));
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
        let y=(((61+index*32) as f32+super::super::sidebar::menu::active_y())*unsafe { GetDpiForWindow(menu) } as f32/96.).round() as i32;
        let x=(super::super::sidebar::menu::active_x()*unsafe { GetDpiForWindow(menu) } as f32/96.).round() as i32;
        unsafe { SendMessageW(menu,WM_LBUTTONDOWN,None,Some(LPARAM(((y<<16)|x) as isize))); }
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
        let order=Turn::begin(&mut text,&a.directory,Some(&endpoint),"").unwrap();
        a.bind_dispatch(Some(order),0);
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
    done(right,&events,&format!("DECKLINE_DISPATCH {nonce} one Codex\n不可重复派单"));
    right.inspect(|a|{
        assert_eq!(a.chat.relay.dispatch_error(),Some(crate::dispatch::Failure::Consumed.message()));
        assert!(!a.chat.relay.can_resend());
        let shared=a.chat.relay.job.as_ref().unwrap();
        assert!(shared.borrow().state==State::Parallel && shared.borrow().ordered);
        assert_eq!(shared.borrow().question,"检查接口\n只读");
        a.chat.relay.cancel();
    });
    left.inspect(|a|assert_eq!(a.sessions.others.len(),2));
}

#[test]
fn dispatch_failure_and_retry_use_the_current_turn_and_preserve_focus() {
    use crate::dispatch::Failure;
    for (request,header,reason,retry) in [
        ("不要派单","old one Codex",Failure::NoToken,true),
        ("可以派单","one Codex",Failure::Missing,true),
        ("开工","old one Codex",Failure::Expired,true),
        ("请 Claude 看","old one Codex",Failure::Target,false),
        ("按分工去修改审核","old one Unknown",Failure::Invalid,false),
    ] {
        let (_window,left,right)=setup();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|{
            a.chat.client=Some(owner);
            a.draft.replace(request);
            a.submit(a.hwnd);
            a.draft.replace("保留我的草稿");
        });
        assert_eq!(first().unwrap().contains("DECKLINE_DISPATCH"),reason!=Failure::NoToken);
        done(right,&events,&format!("DECKLINE_DISPATCH {header}\n核对需求"));
        right.draw();
        let (x,y)=right.inspect(|a|{
            assert_eq!(a.chat.relay.dispatch_error(),Some(reason.message()));
            assert_eq!(a.chat.relay.can_resend(),retry);
            assert_eq!(a.info,reason.message());
            assert!(a.header_info.is_some());
            let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
            ((w-60.) as i32,(h-a.composer(h)-FOOT-a.file_bar()-a.task_bar()-16.) as i32)
        });
        left.inspect(|a|assert!(a.sessions.others.is_empty()));
        if !retry { continue }
        unsafe { let _=ShowWindow(left.hwnd,SW_HIDE); let _=SetFocus(Some(right.draft)); }
        let focus=unsafe { GetFocus() };
        assert_eq!(focus,right.draft);
        right.click(x,y);
        assert_eq!(unsafe { GetFocus() },focus);
        assert_ne!(unsafe { GetWindowLongW(left.hwnd,GWL_STYLE) } as u32 & WS_VISIBLE.0,0);
        left.inspect(|a|assert!(a.sessions.previews.contains(&a.chat.key) && a.chat.relay.live()));
        right.inspect(|a|{
            assert!(a.chat.relay.live() && !a.chat.relay.can_resend());
            assert_eq!(a.chat.relay.job.as_ref().unwrap().borrow().question,"核对需求");
            assert_eq!(a.draft.text(),"保留我的草稿");
            a.resend_dispatch();
            assert_eq!(a.chat.relay.history.len(),1);
            a.chat.relay.cancel();
        });
    }
}

#[test]
fn failed_resend_refreshes_header_and_keeps_the_proposal() {
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    right.inspect(|a|{
        a.chat.client=Some(owner);
        a.draft.replace("开工");
        a.submit(a.hwnd);
    });
    assert!(first().is_some());
    done(right,&events,"DECKLINE_DISPATCH old one Codex\n再看一次");
    left.inspect(|_|right.inspect(|a|{
        let before=a.info.clone();
        a.header_info=None;
        a.resend_dispatch();
        assert_ne!(a.info,before);
        assert_eq!(a.header_info.as_ref(),Some(&(a.chat.key,a.info.clone())));
        assert!(a.chat.relay.can_resend());
    }));
}

#[test]
fn parallel_restores_hidden_secondary_window_without_activating_it() {
    let (_window,left,right)=setup();
    screens::switch(screens::Mode::Chats).unwrap();
    let second=screens::diff_host();
    let (src,dst)=if screens::host(0)==second { (right,left) } else { (left,right) };
    let (owner,events,read)=Client::local_queue();
    src.inspect(|a|{
        a.chat.client=Some(owner);
        a.draft.replace("没问题，进行修改吧。按分工去修改审核");
        a.submit(a.hwnd);
    });
    let text=read().unwrap();
    let token=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
    unsafe {
        let _=ShowWindow(second,SW_HIDE);
        let _=SetFocus(Some(src.draft));
    }
    assert_eq!(unsafe { GetFocus() },src.draft);
    done(src,&events,&format!("DECKLINE_DISPATCH {token} parallel Claude,Codex\n检查方案"));
    assert_eq!(unsafe { GetFocus() },src.draft);
    assert!(unsafe { IsWindowVisible(second).as_bool() });
    dst.inspect(|a|{
        assert_eq!(a.chat.agent(),"Claude");
        assert_eq!(a.sessions.previews.len(),2);
        assert!(a.header_layout(448.).visible().filter(|&i|a.sessions.previews.contains(&a.slot(i).key)).count()==2);
    });
    src.inspect(|a|a.chat.relay.cancel());
    screens::switch(screens::Mode::Joined).unwrap();
}

#[test]
fn chain_git_wait_resets_warning_and_requires_resume_after_block() {
    use crate::guard::Decision;
    for result in [Decision::Denied,Decision::TimedOut,Decision::WindowFailed] {
        let (_window,left,right)=setup();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|{
            a.chat.client=Some(owner);
            a.draft.replace("开工");
            a.submit(a.hwnd);
        });
        let text=first().unwrap();
        let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
        done(right,&events,&format!("DECKLINE_DISPATCH {nonce} chain Gemini,Codex\n检查接口"));
        let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
        let (worker,_reply,read)=Client::local_queue();
        left.inspect(|a|{
            a.slot_mut(2).client=Some(worker);
            let mut j=job.borrow_mut();
            let p=j.current();
            let text=j.message(false);
            assert!(text.contains("第 1/2 步") && text.contains(&format!("Codex #{}",j.people[2].number)));
            assert!(text.contains("不能自行派单") && text.contains("若被拒绝或超时") && !text.contains("单跳派单"));
            j.sent(p.turn);
            j.warned=true;
            drop(j);
            a.chat.git_wait=Some((next_key(),42,"git push".into()));
            sync_request(&a.chat);
            assert!(!job.borrow().warned);
            assert_eq!(job.borrow().attention().unwrap().label,chat::git_label());
            assert_eq!(activity(a)[0],1);
            a.chat.git_wait=None;
            sync_request(&a.chat);
            assert!(job.borrow().attention().is_none());
            let mut j=job.borrow_mut();
            let reply=(result!=Decision::WindowFailed).then_some("没有执行");
            assert!(j.finish_turn(p.key,p.turn,true,false,reply,Some(result)));
            assert!(j.step==Step::Review && j.state==State::Ready && j.paused);
            assert!(j.status().contains("已暂停") && j.log.last().unwrap().contains("已暂停"));
        });
        tick(right.hwnd);
        assert!(read().is_none());
        right.draw();
        right.inspect(|a|{
            let w=a.size.0 as f32/a.scale;
            a.click_card(w,300.,w-130.,300.-a.card_height()+12.);
        });
        assert!(job.borrow().awake());
        tick(right.hwnd);
        let text=read().unwrap();
        assert!(text.contains("第 2/2 步") && text.contains("自动送回发起会话汇总") && text.contains("禁止再派单"));
        assert!(text.contains(if result==Decision::WindowFailed { result.reason() } else { "没有执行" }));
        tick(right.hwnd);
        assert!(read().is_none());
    }
}

#[test]
fn chain_switches_only_on_the_second_send() {
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    right.inspect(|a|{
        a.chat.client=Some(owner);
        a.draft.replace("开工");
        a.submit(a.hwnd);
    });
    let text=first().unwrap();
    let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
    done(right,&events,&format!("DECKLINE_DISPATCH {nonce} chain Gemini,Codex\n检查接口"));
    let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
    let (worker,_reply,read)=Client::local_queue();
    left.inspect(|a|{
        assert_eq!(a.chat.agent(),"Gemini");
        assert_eq!(a.sessions.previews.len(),1);
        a.slot_mut(2).client=Some(worker);
    });
    {
        let mut j=job.borrow_mut();
        let p=j.current();
        j.sent(p.turn);
        assert!(j.finish(p.key,p.turn,true,Some("第一步完成")));
    }
    unsafe { let _=SetFocus(Some(right.draft)); }
    tick(right.hwnd);
    assert!(read().unwrap().contains("第一步完成"));
    assert_eq!(unsafe { GetFocus() },right.draft);
    left.inspect(|a|{
        assert_eq!(a.chat.agent(),"Codex");
        assert_eq!(a.sessions.previews.len(),2);
        assert_eq!(a.header_layout(900.).count,3);
    });
}

#[test]
fn dispatch_cap_rejects_changed_repository_before_receiving_an_order() {
    let tmp=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(tmp.0.join(".git")).unwrap();
    let head=tmp.0.join(".git/HEAD");
    std::fs::write(&head,"ref: refs/heads/one").unwrap();
    let (_window,_,_)=setup();
    activate(&tmp.0).unwrap();
    let [left,right]=current().unwrap().panes;
    let s=start(right,left);
    let before=left.inspect(|a|a.sessions.others.len());
    std::fs::write(head,"ref: refs/heads/two").unwrap();
    let result=menu::reserve(s,Worker::Invite(menu::Invite::Parallel),false,None,true);
    assert!(matches!(result,Err(s) if s.contains("分支")));
    left.inspect(|a|assert_eq!(a.sessions.others.len(),before));
}

#[test]
fn a_confirmed_adjustment_can_restrict_or_cancel_an_order_before_it_leaves() {
    for (change,allowed,stale) in [("不用派单了，直接回复",false,false),("只给 Claude 复核",false,false),("只给 Gemini 复核",true,false),("不要让界面变复杂",true,false),
        ("不用派单，自己检查",false,true),("只给 Claude 复核",false,true),("之前让 Gemini 检查过，这次只给 Claude",false,false)] {
        let (_window,left,right)=setup();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|{
            a.chat.client=Some(owner);
            a.chat.access=Permission::Full;
            a.draft.replace("让另外两位核对");
            a.submit(a.hwnd);
        });
        let prompt=first().unwrap();
        let nonce=prompt.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
        running(right,&events);
        let turn=right.inspect(|a|{
            a.chat.redirect=Some(true);
            a.draft.replace(change);
            a.send_busy(false);
            assert!(a.chat.steering());
            a.chat.turn
        });
        events.send(Event::Steered(turn,true)).unwrap();
        let nonce=if stale { "expired" } else { nonce };
        done(right,&events,&format!("DECKLINE_DISPATCH {nonce} one Gemini\n核对配置"));
        right.inspect(|a|{
            assert_eq!(a.chat.relay.live(),allowed,"{change}");
            if !allowed {
                assert!(!a.chat.relay.can_resend(),"{change}");
                assert!(a.chat.relay.dispatch_error().is_some());
            }
        });
        if !allowed { left.inspect(|a|assert!(a.sessions.others.is_empty())); }
    }
}

#[test]
fn cancelling_before_dispatch_does_not_depend_on_the_clients_steer_receipt() {
    for refused in [false,true] {
        let (_window,left,right)=setup();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|{
            a.chat.client=Some(owner);
            a.draft.replace("让另外两位核对");
            a.submit(a.hwnd);
        });
        let prompt=first().unwrap();
        let nonce=prompt.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
        running(right,&events);
        let turn=right.inspect(|a|{
            a.chat.redirect=Some(true);
            a.draft.replace("请取消派单");
            a.send_busy(false);
            assert!(a.chat.steering());
            a.chat.turn
        });
        if refused { events.send(Event::Steered(turn,false)).unwrap(); }
        done(right,&events,&format!("DECKLINE_DISPATCH {nonce} one Gemini\n核对配置"));
        right.inspect(|a|{
            assert!(!a.chat.relay.live() && !a.chat.relay.can_resend(),"拒收={refused}");
            assert!(a.chat.relay.dispatch_error().is_some_and(|s|s.contains("未发送")));
            assert_eq!(a.draft.text(),"请取消派单");
            a.draft.replace("新任务，请让 Gemini 核对");
            a.submit(a.hwnd);
            assert!(a.chat.busy && a.chat.turn!=turn);
            assert_eq!(a.chat.tasks.order_targets,None,"上一轮的撤回不影响新任务");
        });
        left.inspect(|a|assert!(a.sessions.others.is_empty()));
    }
}

#[test]
fn dispatch_cap_from_original_request_survives_omitted_restrictions() {
    for (access,instruction,want) in [
        (Permission::Read,"让 Claude 和 Gemini 调查","只读"),
        (Permission::Review,"让 Claude 和 Gemini 评审","改动前询问"),
        (Permission::Full,"让 Claude 和 Gemini 只读调查","只读"),
        (Permission::Full,"先看记录\n\x60\x60\x60txt\n让 Codex 修改\n\x60\x60\x60\n让 Claude 和 Gemini 只读调查","只读"),
        (Permission::Full,"让 Claude 修改\n让 Gemini 只读复核","分开"),
        (Permission::Full,"让 Claude 和 Gemini 独立评审","完整权限"),
        (Permission::Full,"让 Claude 修复只读模式，让 Gemini 只读复核","分开"),
    ] {
        let (_window,_left,right)=setup();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|{
            a.chat.access=access;
            a.chat.client=Some(owner);
            a.draft.replace(instruction);
            a.submit(a.hwnd);
        });
        let text=first().unwrap();
        let token=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
        done(right,&events,&format!("DECKLINE_DISPATCH {token} parallel Claude,Gemini\n调查配置"));
        right.inspect(|a|{
            let job=a.chat.relay.job.as_ref().unwrap().borrow();
            assert_eq!(job.people.len(),3);
            if want=="分开" {
                assert_eq!(job.people[1].mode,"完整权限");
                assert_eq!(job.people[2].mode,"只读");
            } else {
                for peer in &job.people[1..] { assert_eq!(peer.mode,want); }
            }
        });
    }
}

#[test]
fn dispatch_cap_applies_to_manual_invites_and_preserves_original_tabs() {
    for mode in [menu::Invite::Chain,menu::Invite::Parallel] {
        let (_window,left,right)=setup();
        right.inspect(|a|a.chat.access=Permission::Review);
        let job=menu::reserve(start(right,left),Worker::Invite(mode),false,None,true).unwrap();
        assert!(job.borrow().people[1..].iter().all(|p|p.mode=="改动前询问"));
    }
    let (_window,left,right)=setup();
    let original=left.inspect(|a|{
        a.chat.access=Permission::Full;
        a.chat.meter.next=Some(crate::codex::usage::Settings {model:"gpt-5.4".into(),effort:"high".into()});
        Address::at(a,&a.chat)
    });
    right.inspect(|a|a.chat.access=Permission::Read);
    let job=menu::reserve(start(right,left),Worker::Existing(original),false,None,true).unwrap();
    let member=job.borrow().people[1];
    assert_eq!(member.mode,"只读");
    assert_ne!(member.key,original.key);
    left.inspect(|a|assert_eq!(Address::at(a,&a.chat),original));
}

#[test]
fn dispatch_both_orders_keep_roles_and_return_every_reply_in_request_order() {
    for mode in ["parallel","chain"] {
        let (_window,left,right)=setup();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|{
            a.chat.client=Some(owner);
            a.chat.access=Permission::Full;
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
            assert_eq!(a.chat.agent(),"Gemini");
            assert_eq!(a.sessions.previews.len(),if mode=="parallel" { 2 } else { 1 });
            assert_eq!(a.header_layout(900.).count,1+a.sessions.previews.len());
            assert!(a.chat.access==Permission::Full && !a.chat.busy);
            assert_eq!(a.slot(2).agent(),"Claude");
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
    // 手动协作的成员任务末尾带上协作编号约束，任务原文不变。
    let id=next.borrow().id.clone();
    assert_eq!(second().as_deref(),Some(format!("只核对代号{}",crate::relay_text::member_task(&id)).as_str()));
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
            if i>0 { assert!(prompt.contains(&format!("上次任务号 {previous}"))); }
            let follow=if i==0 {String::new()} else {format!(" follow {previous}")};
            done(right,&events,&format!("DECKLINE_DISPATCH {nonce} one Codex{follow}\n处理第{i}项"));
            previous=right.inspect(|a|a.chat.relay.job.as_ref().unwrap().borrow().id.clone());
            left.inspect(|a|{
                assert_eq!(a.sessions.others.len(),expected,"{i}");
                // 上一轮做完的队友收起来，标签上只留自己的会话和这一轮的队友。
                assert_eq!(a.header_layout(900.).count,2);
                assert_eq!(a.sessions.active,expected);
                let c=&mut a.chat;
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
            left.inspect(|a|assert!((1..=expected).all(|i|!a.slot(i).marks.archived && a.slot(i).relay.background())));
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
        assert!(a.chat.relay.background() && !a.chat.marks.archived && !a.chat.busy);
        assert_eq!(a.chat.number,3);
        let (client,_events,read)=Client::local_queue();
        a.chat.client=Some(client);
        a.draft.replace("我来接手");
        a.submit(a.hwnd);
        assert_eq!(read().as_deref().map(crate::dispatch::original),Some("我来接手"));
        assert!(!a.chat.relay.background() && !a.chat.marks.archived);
    });
}

#[test]
fn cancelled_dispatch_stays_open_on_view_and_never_restarts() {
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
    left.inspect(|a|assert!(a.chat.relay.background() && !a.chat.marks.archived && !a.chat.busy));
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
            a.chat.client=Some(worker);
        });
        right.draw();
        right.inspect(|a|{
            assert!(a.card_height()>0. && a.card_height()<40.,"协作条只占一行");
            a.click_card(600.,400.,if decision=="cancel" {550.} else {470.},382.);
        });
        tick(right.hwnd);
        assert!(second().is_none());
        if decision=="cancel" { continue }
        right.draw();
        right.inspect(|a|a.click_card(600.,400.,470.,382.));
        tick(right.hwnd);
        let sent=second().unwrap();
        assert!(sent.starts_with("仅检查方案里的接口") && !sent.contains("这条草稿") && !sent.contains("DECKLINE_DISPATCH"));
        if decision=="oversize" {
            let answer="a".repeat(MAX_REPLY+1);
            for event in [Event::Running,Event::Text(answer.clone()),Event::FinalText(answer.clone()),Event::Done] { reply.send(event).unwrap(); }
            left.inspect(|a|a.poll(a.hwnd));
            tick(right.hwnd);
            right.draw();
            right.inspect(|a|{
                assert!(a.chat.relay.status().unwrap().contains("128 KB"));
                assert_eq!(a.chat.relay.history[0].borrow().answers[0].text,answer);
                // 成员进度和原始回复都在右侧详情抽屉里看，不再占用底部多行。
                a.click_card(600.,400.,100.,382.);
                let d=a.drawer.as_mut().unwrap();
                let rows=(0..d.reader.history.rows.len()).map(|i|d.reader.history.text(i).to_owned()).collect::<Vec<_>>();
                assert!(rows.iter().any(|r|r.contains("超过 128 KB") && r.contains("看原文")),"{rows:?}");
                assert!(rows.iter().any(|r|r.starts_with("aaaa")));
                assert_eq!(a.draft.text(),"这条草稿绝不能发出");
            });
            assert!(first().is_none() && second().is_none());
            continue
        }
        done(left,&reply,&format!("DECKLINE_DISPATCH {nonce} one Gemini\n不可嵌套"));
        right.draw();
        right.inspect(|a|{
            a.click_card(600.,400.,100.,382.);
            let d=a.drawer.as_mut().unwrap();
            let rows=(0..d.reader.history.rows.len()).map(|i|d.reader.history.text(i).to_owned()).collect::<Vec<_>>();
            assert!(rows.iter().any(|r|r.contains("已回复 ✓")) && rows.iter().any(|r|r.contains("仅检查方案里的接口")),"{rows:?}");
            assert!(!rows.iter().any(|r|r.contains("DECKLINE_DISPATCH")),"{rows:?}");
            a.click_card(600.,400.,100.,382.);
            assert!(a.drawer.is_none(),"再点一次收起");
        });
        tick(right.hwnd);
        let report=first().unwrap();
        assert!(report.contains("不可嵌套") && report.contains("请汇总") && !report.contains("这条草稿"));
        done(right,&events,"已经汇总");
        tick(right.hwnd);
        assert!(first().is_none() && second().is_none());
        right.inspect(|a|assert_eq!(a.draft.text(),"这条草稿绝不能发出"));
        left.inspect(|a|assert!(!a.chat.marks.archived && a.sessions.previews.contains(&a.chat.key)));
    }
}

#[test]
fn manual_recipients_show_english_seats_availability_and_original_titles() {
    let (_window,left,right)=setup();
    let start=start(left,right);
    right.inspect(|a|{
        a.chat.access=Permission::Full;
        a.chat.marks.name="原题  keep".into();
        let recipient=|a:&App|{
            crate::language::set(true);
            let rows=menu::choices(a,&start);
            crate::language::set(false);
            let row=rows[0].children.iter().find(|r|r.title.ends_with("原题  keep")).unwrap();
            (row.title.clone(),row.command.is_some())
        };
        let (idle,enabled)=recipient(a);
        assert!(enabled && idle.starts_with("Send to ") && idle.ends_with("Codex #2 New · Read only · 原题  keep"),"{idle}");
        a.chat.busy=true;
        assert_eq!(recipient(a),("Codex #2 · Busy · 原题  keep".into(),false));
        a.chat.busy=false;
        a.draft.replace("草稿  原文");
        assert_eq!(recipient(a),("Codex #2 · Has draft · 原题  keep".into(),false));
        assert_eq!(a.draft.text(),"草稿  原文");
    });
}

#[test]
fn pending_steps_follow_the_language_and_keep_questions_and_answers() {
    let peers=(1..=3).map(|key|Address {number:key as u32,mode:"只读",side:usize::from(key==2),pane:HWND::default(),key,turn:0,agent:"Codex"}).collect();
    let mut j=Job::new("ABCD1234".into(),peers,"原题  keep".into());
    j.step=Step::Work;
    j.sent(1);
    assert_eq!(j.lines()[0],"任务 ABCD1234 Codex #1 发起 · Codex #2 执行");
    assert_eq!(j.log[0],"执行 Codex #2 · 已发出，等待接收");
    assert_eq!(j.handle_question("ASK_OWNER ABCD1234-1\n问题  keep"),Some(true));
    assert_eq!(j.handle_question("ASK_USER ABCD1234-1\n问题  keep"),Some(true));
    let raw=j.message(false);
    crate::language::set(true);
    let pending=j.pending_text();
    let original=j.message(false);
    let steps=[Step::Plan,Step::Work,Step::Review,Step::Revise,Step::Report,Step::Clarify].map(Step::display_title);
    crate::language::set(false);
    assert_eq!(steps,["Analysis","Execution","Review","Recheck","Summary","Clarification"]);
    assert_eq!(pending,("Task ABCD1234 · 原题  keep\nCodex #1 asked. Codex #2 continues after your answer: Execution".into(),"问题  keep".into()));
    // 工作台自己写的步骤说明跟着界面语言，用户的原题和两边的问答一字不动。
    assert!(original.starts_with("〔Deckline relay ABCD1234 · Clarification〕") && raw.starts_with("〔Deckline 接力 ABCD1234 · 答疑〕"));
    for text in [&raw,&original] { assert!(text.contains("\n原题  keep\n") && text.contains("〕\n问题  keep\n"),"{text}"); }
    assert!(j.pending_text().0.ends_with("Codex #1 提问，答复后由 Codex #2 继续执行"));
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
            assert_eq!(a.sessions.others[0].marks.archived,action=="archive","{action}");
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
        right.inspect(|a|a.chat.access=Permission::Full);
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
    for answer in [String::new(),"长".repeat(MAX_REPLY)] {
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
            assert!(reason.contains("128 KB") && !reason.contains("中断"),"{reason}");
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
    // 协作中的排队改为「稍后发送」，留给发起人在汇总时一并送达，不进普通排队、不打断本步。
    right.inspect(|a|{
        a.draft.replace("汇总时再说");
        a.toggle_queue();
        assert!(!a.chat.queued() && a.draft.text().is_empty() && a.chat.relay.notes()==1,"{}",a.info);
    });
    done(right,&sent,"计划");
    right.inspect(|a|{
        a.draft.replace("不介入接力");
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
    let task=inbox().unwrap();
    assert!(task.contains("计划") && !task.contains("汇总时再说") && inbox().is_none(),"发起人的补充只在汇总时送达");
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
    let peers=(1..=2).map(|key|Address {number:key as u32,mode:"只读",side:usize::from(key==1),pane:HWND::default(),key,turn:0,agent:"Codex"}).collect();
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
    assert!(j.lines()[0].contains("Codex #1 发起 · Codex #2 执行"));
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
        assert!(origin().unwrap().strip_suffix(report_rule()).unwrap().ends_with("唯一有效的回复"));
        assert!(parallel::use_one(&job,1).is_err() && origin().is_none());
    }
}

// 手动并行先跑发起轮时排给「后续执行人」的补充，绑定选定的那位成员，进入并行后随它自己的任务发出，
// 不附给另一位；确认接收前随后台保存，接回后不丢。不能原生追加的并行成员不出现在「立即调整」的对象里。
#[test]
fn a_note_for_a_manual_parallel_member_rides_on_that_members_own_task_and_survives_parking() {
    use crate::window::steer::Mode;
    let (_window,left,right)=setup();
    let (first,first_events,origin)=Client::local_queue();
    let (second,second_events,peer)=Client::local_queue();
    let (third,_third_events,last)=Client::local_queue();
    let (worker,extra)=left.inspect(|a|{
        a.chat.client=Some(second);
        a.chat.explicit=true;
        a.chat.no_steer=true;
        let worker=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(third);
        a.chat.explicit=true;
        (worker,Address::at(a,&a.chat))
    });
    right.inspect(|a|a.chat.client=Some(first));
    let job=menu::launch(start(right,left),Worker::Parallel(worker,extra),false,None,true).unwrap();
    assert!(origin().is_some());
    let owner=right.inspect(|a|{
        a.set_mode(Mode::Later);
        a.chat.compose.target=Some(Target::Next);
        a.chat.compose.bound=a.target_for(Target::Next,Mode::Later).ok().map(|s|(s.key,s.step));
        assert_eq!(a.chat.compose.bound.map(|b|b.0),Some(worker.key));
        a.draft.replace("只给甲的补充");
        a.send_compose();
        assert!(a.draft.text().is_empty(),"{}",a.info);
        a.chat.key
    });
    // 发起轮结束，进入并行：补充随甲自己的任务发出，乙没有。
    done(right,&first_events,"第一条");
    tick(right.hwnd);
    let to_first=peer().unwrap();
    let to_second=last().unwrap();
    assert!(to_first.contains("〔用户补充 · 协作中追加〕\n只给甲的补充"),"{to_first}");
    assert!(!to_second.contains("只给甲的补充"),"不附给另一位：{to_second}");
    assert!(job.borrow().notes.is_empty() && job.borrow().branch_notes[0].len()==1 && job.borrow().attached.is_empty());
    // 甲不能原生追加：在甲的会话里，「立即调整」不列当前执行人。
    left.inspect(|a|{
        a.select_slot(0);
        a.set_mode(Mode::Steer);
        assert!(!a.targets().contains(&Target::Current),"{:?}",a.targets());
    });
    // 确认接收前随后台保存，接回后原文与写入者都在。
    let state=park();
    assert!(state.contains("只给甲的补充") && state.contains("branchNotes"),"{state}");
    for p in [left,right] { p.inspect(|a|{ for i in 0..=a.sessions.others.len() { a.slot_mut(i).relay.job=None; } }); }
    resume_parked(&state);
    let job2=right.inspect(|a|a.chat.relay.job.clone()).expect("接回");
    {
        let j=job2.borrow();
        assert_eq!(j.branch_notes[0].len(),1);
        assert_eq!((j.branch_notes[0][0].from,j.branch_notes[0][0].key,j.branch_notes[0][0].text.as_str()),(owner,worker.key,"只给甲的补充"));
        assert!(!j.branch_received[0]);
    }
    // 甲确认接收后才算送达，之后结束不再退回。
    running(left,&second_events);
    assert!(job2.borrow().branch_received[0]);
    right.inspect(|a|a.chat.relay.cancel());
    right.inspect(|a|{ a.settle_compose(); assert!(a.chat.spare.iter().all(|d|d.0!="只给甲的补充"),"已送达的不退回"); });
}

// 手动并行停在「待发起人选择回传」时重启：留给发起人的补充随加密现场保存，恢复后在汇总时送达。
#[test]
fn a_restored_choice_keeps_the_owner_note_for_the_summary() {
    let data={
        let (_window,left,right)=setup();
        let (first,first_events,origin)=Client::local_queue();
        let (second,second_events,peer)=Client::local_queue();
        let (third,third_events,last)=Client::local_queue();
        let worker=left.inspect(|a|{ a.chat.client=Some(second); a.chat.id="one".into(); a.chat.explicit=true; Address::at(a,&a.chat) });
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
        let owner=right.inspect(|a|a.chat.key);
        job.borrow_mut().notes.push(Note { to:Target::Owner,role:0,key:owner,step:Step::Work,sends:0,from:owner,text:"汇总时一并核对".into() });
        restore::snapshot().unwrap()
    };
    assert!(data.contains("汇总时一并核对"));
    let (_window,_,_)=setup();
    restore::restore(&Json::parse(&data).unwrap()).unwrap();
    let [_,right]=panes::visible().unwrap();
    tick(right.hwnd);
    let (first,_,origin)=Client::local_queue();
    let job=right.inspect(|a|{
        a.chat.cold=false;
        a.chat.client=Some(first);
        a.chat.relay.job.clone()
    }).expect("恢复待选择");
    let owner=right.inspect(|a|a.chat.key);
    assert!(job.borrow().notes.iter().any(|n|n.text=="汇总时一并核对" && n.from==owner),"补充与写入者恢复");
    parallel::use_one(&job,1).unwrap();
    tick(right.hwnd);
    let summary=origin().unwrap();
    assert!(summary.contains("〔用户补充 · 协作中追加〕\n汇总时一并核对") && summary.contains("唯一有效的回复"),"{summary}");
}

#[test]
fn english_relay_routes_and_status_follow_the_current_language() {
    let people=(1..=3).map(|key|Address {number:key as u32,mode:"只读",side:usize::from(key!=1),pane:HWND::default(),key,turn:0,agent:"Codex"}).collect();
    let mut j=Job::new("ABCD1234".into(),people,"任务  发起 · 执行".into());
    j.step=Step::Review;
    crate::language::set(true);
    let shown=|j:&Job|j.lines().iter().map(|l|menu::display_log(l)).collect::<Vec<_>>();
    assert_eq!(shown(&j),["Task ABCD1234 · Owner: Codex #1 · Worker: Codex #2","Independent review by Codex #3","ABCD1234 · Codex #3 · Review · Ready to send"]);
    assert!(j.message(false).starts_with("〔Deckline relay ABCD1234 · Review〕") && j.message(false).contains("\n任务  发起 · 执行\n"));
    j.direct=true;
    j.ordered=true;
    j.step=Step::Work;
    j.state=State::Sent;
    assert_eq!(shown(&j),["Team ABCD1234 · Owner: Codex #1","Codex #2 → Codex #3 → Original chat","ABCD1234 · Codex #2 · Step 1/2 · Awaiting receipt"]);
    j.parallel=Some([Branch::Ready,Branch::Done("保留  原文".into())]);
    j.state=State::Parallel;
    assert_eq!(shown(&j)[1],"Codex #2 + Codex #3 → Original chat");
    assert_eq!(j.status(),"Codex #2 Ready to send · Codex #3 Replied");
    crate::language::set(false);
    assert_eq!(j.status(),"Codex #2 待发送 · Codex #3 已回复");
}

#[test]
fn team_logs_and_tab_names_follow_the_language_even_after_a_restart() {
    // 每一种工作台会写进过程记录的行，和它的英文。
    let log=[
        ("已派单 · 依次 · Codex → Gemini","Dispatched · In order · Codex → Gemini"),
        ("第 1/2 步 Codex #2 · 已发出，等待接收","Step 1/2 Codex #2 · Awaiting receipt"),
        ("执行 Codex #2 · 已回复","Execution Codex #2 · Replied"),
        ("复核 · Claude #3 · 退回原执行者","Review · Claude #3 · sent back to the worker"),
        ("执行 · Codex · 请发起人答疑","Execution · Codex · Asked owner for clarification"),
        ("答疑 · Codex · 已答复，返回原步骤","Clarification · Codex · Answered. Resuming previous step"),
        ("执行 · Codex #2 · 已写入并回读 · 第 2 次","Execution · Codex #2 · Written and read back · write 2"),
        ("Codex #2 · 未交付原因：stream closed","Codex #2 · Not delivered: stream closed"),
        ("Codex #2 · 本轮失败，调整未改发，已放回写下它的会话","Codex #2 · The turn failed. Adjustment not sent, returned to the chat that wrote it"),
        ("Codex #2 → Gemini #4 · 已确认替换，仅补发失败项","Codex #2 → Gemini #4 · Replacement confirmed for failed task only"),
        ("1 · Codex #2 · 回复超过 128 KB","1 · Codex #2 · Reply exceeds 128 KB"),
        ("已确认只回传第 2 份，未重新请求","Returning reply 2 only. Not requested again"),
        ("追问 ABCD1234 的第 1 份回复","Follow-up on reply 1 of ABCD1234"),
        ("第 1 轮说完，开始第 2 轮","Round 1 done. Round 2 begins"),
        ("模型原文：保留中文","模型原文：保留中文"),
        ("稍后发送 · 后续执行人 · 检查 A → 原会话","Send later · Next · 检查 A → 原会话"),
        ("已附上，待对方接收 · Codex #2 · 独立复核 · 已回复","Attached, awaiting receipt · Codex #2 · 独立复核 · 已回复"),
        ("检查 A → 原会话","检查 A → 原会话"),
        ("未核实本轮完整答复，已停发","Final reply unverified. Delivery stopped"),
        ("成员或轮次已变，已停发","Session or turn changed. Delivery stopped"),
    ];
    let edge=[
        ("协作 ABCD1234 Codex #1 发起","Team ABCD1234 · Owner: Codex #1"),
        ("Codex #2 → Codex #3 → 原会话","Codex #2 → Codex #3 → Original chat"),
        ("稍后发送 · 后续执行人 · 补充一句","Send later · Next · 补充一句"),
        ("已附上，待对方接收 · 当前执行人 · 补充一句","Attached, awaiting receipt · Current · 补充一句"),
        ("上次执行结果待核对，未自动重发","Check the last result. Nothing was resent"),
    ];
    let people=(1..=3).map(|key|Address {number:key as u32,mode:"只读",side:0,pane:HWND::default(),key,turn:0,agent:"Codex"}).collect();
    let mut j=Job::new("ABCD1234".into(),people,"## 查 a.rs\n第二行".into());
    (j.direct,j.ordered)=(true,true);
    j.log=log.iter().map(|l|l.0.into()).collect();
    let note=|to|Note { to,role:1,key:2,step:Step::Work,sends:0,from:1,text:"补充一句".into() };
    j.notes=vec![note(Target::Next)];
    j.attached=vec![note(Target::Current)];
    let mut ticket=Ticket::default();
    ticket.bind(&Rc::new(RefCell::new(j)),"派单");
    for written in [false,true] {
        crate::language::set(written);
        let back=Ticket::load(&Json::parse(&ticket.snapshot()).unwrap());
        for en in [!written,written] {
            crate::language::set(en);
            let pick=|l:&(&str,&str)|if en { l.1 } else { l.0 }.to_owned();
            for t in [&ticket,&back] { assert_eq!(t.title(),Some(if en { "Task · 查 a.rs" } else { "派单 · 查 a.rs" })); }
            let mut rows=back.lines().iter().map(|l|menu::display_log(l)).collect::<Vec<_>>();
            // 倒数第二行是退出那一刻的状态，照当时的语言留着。
            rows.remove(rows.len()-2);
            assert_eq!(rows,edge[..2].iter().chain(&log).chain(&edge[2..]).map(pick).collect::<Vec<_>>(),"{written} {en}");
        }
    }
    crate::language::set(false);
}

#[test]
fn english_recovery_shows_the_owner_question_worker_status_and_full_menu() {
    let (saved,id,prompt)={
        let (_window,left,right)=setup();
        let (origin,sent,owner)=Client::local_queue();
        let (worker,reply,inbox)=Client::local_queue();
        left.inspect(|a|{ a.chat.client=Some(origin); a.chat.id="owner".into(); });
        let target=right.inspect(|a|{ a.chat.client=Some(worker); a.chat.id="worker".into(); Address::at(a,&a.chat) });
        let mut task=start(left,right);
        task.draft=Rc::new("Check  原题".into());
        left.inspect(|a|a.draft.replace(&task.draft));
        let job=menu::begin(task,Worker::Existing(target),false).unwrap();
        let id=job.borrow().id.clone();
        owner().unwrap();
        done(left,&sent,"保留  计划");
        tick(left.hwnd);
        inbox().unwrap();
        done(right,&reply,&format!("ASK_OWNER {id}-2\nWhich build?"));
        tick(left.hwnd);
        owner().unwrap();
        done(left,&sent,&format!("ASK_USER {id}-3\n问题  keep"));
        let prompt=job.borrow().message(false);
        (restore::snapshot().unwrap(),id,prompt)
    };
    let (_window,_,_)=setup();
    crate::language::set(true);
    restore::restore(&Json::parse(&saved).unwrap()).unwrap();
    let [left,right]=panes::visible().unwrap();
    left.inspect(|a|{
        let (key,_,question)=a.chat.tasks.items().next().unwrap();
        assert_eq!(question,"问题  keep");
        let preview=a.chat.tasks.preview(key).unwrap();
        assert_eq!(preview.lines().next().unwrap(),format!("Restored after restart · Task {id} · Check  原题"));
        assert!(preview.contains("Codex #1 asked. Codex #2 continues after your answer: Execution"));
        assert_eq!(a.chat.status,"Check the restored question and confirm your answer to continue.");
    });
    right.inspect(|a|{
        assert_eq!(a.chat.relay.stages(),Some((2,3)));
        assert_eq!(a.chat.relay.status().unwrap(),"Codex #1 · Clarification · Waiting for answer");
        // 接回来以后的步骤说明用现在的语言，原题和之前的问答还是那些字。
        let now=a.chat.relay.job.as_ref().unwrap().borrow().message(false);
        assert!(now.starts_with(&format!("〔Deckline relay {id} · Clarification〕")) && prompt.starts_with(&format!("〔Deckline 接力 {id} · 答疑〕")));
        for text in [&now,&prompt] { assert!(["Check  原题","保留  计划","Which build?"].iter().all(|s|text.contains(s)),"{text}"); }
    });
    menu::open(right.hwnd);
    let (caption,rows)=sidebar::menu::shown().unwrap();
    sidebar::menu::dismiss();
    assert_eq!(caption,"Team · Owner clarification");
    let titles=rows.iter().map(|(title,_)|title.as_str()).collect::<Vec<_>>();
    assert!(titles.contains(&"View current step · Codex #1 Clarification"));
    assert!(titles.iter().any(|&s|s==format!("Task {id} · Owner: Codex #1 · Worker: Codex #2")),"{titles:?}");
    assert!(titles.contains(&"Analysis Codex #1 · Replied"));
    assert!(titles.contains(&"Execution · Codex · Asked owner for clarification"));
    assert!(titles.contains(&"Clarification · Codex · Waiting for answer"));
    assert_eq!(*titles.last().unwrap(),format!("{id} · Codex #1 · Clarification · Waiting for answer"));
    assert!(titles.iter().all(|s|!s.chars().any(|c|('\u{4e00}'..='\u{9fff}').contains(&c))),"{titles:?}");
    crate::language::set(false);
    right.inspect(|a|{
        let j=a.chat.relay.job.as_ref().unwrap().borrow();
        assert_eq!(j.status(),"Codex #1 · 答疑 · 等你回答");
        assert_eq!(j.log.last().unwrap(),"答疑 · Codex · 等你回答");
        assert_eq!(j.message(false),prompt);
    });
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

fn reader_texts(r:&mut Reader)->Vec<String> { (0..r.history.rows.len()).map(|i|r.history.text(i).to_owned()).collect() }

#[test]
fn three_completion_layers_keep_text_dot_and_notice_apart() {
    for fail in [false,true] {
        let (_window,left,right)=setup();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|{
            a.chat.client=Some(owner);
            a.draft.replace("让 Codex 看看这个方案，再汇总给我");
            a.submit(a.hwnd);
        });
        let text=first().unwrap();
        let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap().to_owned();
        done(right,&events,&format!("DECKLINE_DISPATCH {nonce} one Codex\n仅检查方案里的接口"));
        // 第一层：单次回复触发派单。正文写「已派单」，不亮未读、不发完成通知，协议和编号不进正文。
        right.inspect(|a|{
            let rows=reader_texts(&mut a.reader);
            assert!(rows.iter().any(|r|r.starts_with("已派单 · 用时 ")),"{rows:?}");
            assert!(rows.iter().all(|r|!r.contains("DECKLINE_DISPATCH") && !r.contains(&nonce)),"{rows:?}");
            assert!(rows.iter().any(|r|r.starts_with("协作任务 · 单独 · Codex · 仅检查方案里的接口")),"{rows:?}");
            assert!(!a.chat.unread && a.chat.outcome==Some(Change::Session("已派单")));
        });
        let (worker,reply,second)=Client::local_queue();
        left.inspect(|a|a.chat.client=Some(worker));
        tick(right.hwnd);
        let sent=second().unwrap();
        // 红线：真实发出的任务正文和工作台约束不受展示层精简影响。
        assert!(sent.starts_with("仅检查方案里的接口") && sent.ends_with(crate::relay_text::SINGLE_HOP),"{sent}");
        left.inspect(|a|{
            let rows=reader_texts(&mut a.reader);
            assert!(rows.iter().any(|r|r=="协作任务 · 仅检查方案里的接口 · 原文 1 行"),"{rows:?}");
            assert!(rows.iter().all(|r|!r.contains("单跳派单")),"{rows:?}");
        });
        done(left,&reply,if fail { "" } else { "接口没问题" });
        // 第二层：下游单步交接。正文写「第 N/M 步已交接」，不亮未读，侧栏记为已交接。
        left.inspect(|a|{
            let rows=reader_texts(&mut a.reader);
            assert_eq!(rows.iter().any(|r|r.starts_with("第 1/1 步已交接 · 用时 ")),!fail,"{rows:?}");
            assert!(!a.chat.unread || fail);
            if !fail { assert_eq!(a.chat.outcome,Some(Change::Session("已交接"))); }
        });
        right.draw();
        right.inspect(|a|{
            let states=a.reader.receipt_states.values().map(|v|v.0).collect::<Vec<_>>();
            assert_eq!(states,[if fail { "未交付" } else { "已回复 ✓" }],"正文协作回执与协作条同一口径");
        });
        tick(right.hwnd);
        if fail {
            assert!(first().is_none());
            right.inspect(|a|assert!(reader_texts(&mut a.reader).iter().all(|r|!r.starts_with("协作完成"))));
            continue
        }
        assert!(first().unwrap().contains("请汇总"));
        done(right,&events,"已经汇总");
        // 第三层：整个协作交付。正文写总用时，发起会话按普通完成计未读并通知。
        right.inspect(|a|{
            let rows=reader_texts(&mut a.reader);
            assert!(rows.iter().any(|r|r.starts_with("协作完成 · 总用时 0 分 ")),"{rows:?}");
            assert_eq!(a.chat.outcome,Some(Change::Done));
        });
    }
}

#[test]
fn duties_set_on_the_team_page_travel_with_the_task_and_cap_its_access() {
    use crate::roles::{Duty,mark,Roles,save};
    for mode in ["one","parallel"] {
        let (_window,left,right)=setup();
        let mut roles=Roles::default();
        roles[2].duty=Duty::Review;
        roles[2].read_only=true;
        roles[1].note="只看接口".into();
        save(&roles).unwrap();
        let (owner,events,first)=Client::local_queue();
        right.inspect(|a|{
            a.chat.access=Permission::Full;
            a.chat.client=Some(owner);
            a.draft.replace("让 Gemini 和 Claude 讨论");
            a.submit(a.hwnd);
        });
        let text=first().unwrap();
        let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
        done(right,&events,&format!("DECKLINE_DISPATCH {nonce} {mode} {}\n讨论这个方案",if mode=="one" { "Gemini" } else { "Gemini,Claude" }));
        let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
        let people=job.borrow().people.clone();
        assert_eq!(people[1].access(),Permission::Read,"设成只看不改的一家用只读打开");
        if mode=="parallel" { assert_eq!(people[2].access(),people[0].access(),"没设的一家照旧"); }
        let sent=|agent:&str|job.borrow().compose(false,&crate::roles::brief(agent));
        let gemini=sent("Gemini");
        assert!(gemini.starts_with("讨论这个方案") && gemini.contains(mark()) && gemini.contains("找实际问题") && !gemini.contains("只看接口"),"{gemini}");
        assert!(sent("Claude").contains("只看接口") && !sent("Codex").contains(mark()));
        assert!(!job.borrow().message(true).contains(mark()),"阅读区里只显示任务本身");
        save(&Roles::default()).unwrap();
        let _=left;
    }
}

#[test]
fn an_order_to_edit_still_keeps_the_reviewer_read_only() {
    let (_window,_left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    right.inspect(|a|{
        a.chat.access=Permission::Full;
        a.chat.client=Some(owner);
        a.draft.replace("让 Gemini 实现，让 Claude 复核");
        a.submit(a.hwnd);
    });
    let text=first().unwrap();
    let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
    done(right,&events,&format!("DECKLINE_DISPATCH {nonce} chain Gemini,Claude write\nGemini 实现。Claude 只看不改，独立复核实际改动。"));
    let people=right.inspect(|a|a.chat.relay.job.clone().unwrap()).borrow().people.clone();
    assert_eq!([people[1].access(),people[2].access()],[Permission::Full,Permission::Read]);
}

#[test]
fn the_lead_inside_a_cli_sends_work_out_and_gets_the_answers_back() {
    use crate::{ask,profile::Flow};
    let (_window,left,right)=setup();
    let (tx,orders)=mpsc::channel();
    let seat=ask::Seat::open(ask::guide(Flow::Auto,"Claude"),move |o|tx.send(o).is_ok()).unwrap();
    let say=|text:&str|ask::say(seat.pass(),text);
    let cli=right.inspect(|a|{ a.chat.access=Permission::Full; a.chat.flow=Some(Flow::Auto); crate::window::terminal::tests::fake_cli(a) });
    // 派一张单，返回任务号。
    let send=|text:&str|{ let id=say(text)[1..].to_owned(); let o=orders.try_recv().unwrap(); right.inspect(|a|cli.order(a,o)); id };
    let job=||right.inspect(|a|a.chat.relay.job.clone().unwrap());
    // 队友答完，走真实的分支和收尾。
    let answer=|n:u64,texts:&[&str]|{
        let job=job();
        for (i,text) in texts.iter().enumerate() {
            let mut j=job.borrow_mut();
            j.people[i+1].turn=n;
            let key=j.people[i+1].key;
            if let Some(pair)=&mut j.parallel { pair[i]=Branch::Pending { since:Instant::now(),accepted:true,warned:false }; } else { j.state=State::Sent; j.log.push("单独".into()); }
            j.finish(key,n,!text.is_empty(),Some(text));
        }
        drive(&job,Instant::now());
        drive(&job,Instant::now());
    };
    // 明说要改文件，派的人却全都只能看：不派空单，说清卡在哪。
    right.inspect(|a|cli.ask(a,"让 Gemini 查原因，只查不改"));
    send("ask writable\none Gemini\n修好");
    assert!(say("poll -").contains("用户这次说了只看不改"));
    right.inspect(|a|{ cli.ask(a,"让 Gemini 修好"); a.chat.access=Permission::Read; });
    send("ask writable\none Gemini\n修好");
    assert!(say("poll -").contains("这条会话是只读"));
    right.inspect(|a|a.chat.access=Permission::Full);
    let mut roles=crate::roles::Roles::default();
    roles[2].read_only=true;
    crate::roles::save(&roles).unwrap();
    send("ask writable\none Gemini\n修好");
    assert!(say("poll -").contains("职责"));
    crate::roles::save(&Default::default()).unwrap();
    right.inspect(|a|cli.ask(a,"只让 Gemini 和 Claude 查原因，只查不改"));
    send("ask\none Codex\n查原因");
    assert!(say("poll -").starts_with("F没有派出去"),"用户只点了两家，不能派给第三家");
    let id=send("ask\nparallel Gemini,Claude\n查原因");
    assert_eq!(id,job().borrow().id,"CLI 里看到的任务号和队友栏里的是同一个");
    assert!(job().borrow().people[1..].iter().all(|p|p.access()==Permission::Read),"用户在 CLI 里说只查不改，队友就只读");
    left.inspect(|a|assert_eq!(a.chat.agent(),"Gemini","队友照常出现在队友栏"));
    repaint(&job());
    assert!(say("poll -").starts_with(&format!("W{id} · ")));
    answer(601,&["原因是缓存没清",""]);
    let text=say("poll -");
    assert!(text.starts_with("D〔来自 Gemini #") && text.contains("原因是缓存没清") && text.contains("没有答完") && !text.contains("\n查原因"),"{text}");
    drive(&job(),Instant::now());
    assert!(job().borrow().delivered && job().borrow().state==State::Ended);
    right.inspect(|a|assert!(!a.chat.busy && a.chat.terminal.is_some(),"答复只交回 CLI，不往聊天里发"));
    // 等待断掉以后 CLI 停在那里，替用户叫它去取。
    right.inspect(|a|{ cli.finish(a); cli.screen(a,"> "); cli.got(); });
    let id=send("ask\none Gemini\n再查一处");
    answer(602,&["第二处也查了"]);
    assert_eq!(ask::taken(&id),Some(false));
    right.inspect(|_|assert!(cli.got().is_empty(),"刚做完先等它自己来取"));
    job().borrow_mut().since=Instant::now().checked_sub(std::time::Duration::from_secs(4)).unwrap();
    drive(&job(),Instant::now());
    drive(&job(),Instant::now());
    let typed=right.inspect(|_|cli.got());
    assert!(typed.len()==1 && typed[0].contains(&id) && typed[0].contains("wait"),"{typed:?}");
    right.inspect(|a|{ cli.ask(a,&ask::call(&id)); assert!(a.chat.subject.starts_with("只让 Gemini"),"替他叫的那一声不改会话的题目"); });
    assert!(say(&format!("poll {id}")).contains("第二处也查了"));
    drive(&job(),Instant::now());
    // 派单次数按用户的一次提问算，替他叫的那一声不算新提问。
    for n in 0..2 { send("ask\none Claude\n复核"); answer(700+n,&["没问题"]); say("poll -"); drive(&job(),Instant::now()); }
    send("ask\none Claude\n又一次");
    assert!(say("poll -").contains("4 次"));
    right.inspect(|a|cli.ask(a,"换个问题"));
    // 做到一半 CLI 关了，答复改送回聊天。
    let id=send("ask\none Claude\n最后一件");
    right.inspect(|a|a.chat.terminal=None);
    answer(800,&["做好了"]);
    drive(&job(),Instant::now());
    assert!(!job().borrow().ask && ask::taken(&id).is_none());
}

#[test]
fn teammates_do_their_step_inside_their_own_cli_when_the_user_chose_that() {
    use crate::{ask,profile::Flow,window::terminal::tests::{fake_cli,nudge,stage_clis,staged}};
    use sidebar::settings::{set,Setting};
    let (_window,left,right)=setup();
    set(Setting::Mates(true,true));
    assert!(sidebar::mates_in_cli(true) && !sidebar::mates_in_cli(false),"两种情形分开选");
    let (tx,orders)=mpsc::channel();
    let seat=ask::Seat::open(ask::guide(Flow::Auto,"Claude"),move |o|tx.send(o).is_ok()).unwrap();
    let say=|text:&str|ask::say(seat.pass(),text);
    let cli=right.inspect(|a|{ a.chat.access=Permission::Full; a.chat.flow=Some(Flow::Auto); fake_cli(a) });
    stage_clis();
    let send=|text:&str|{ right.inspect(|a|cli.ask(a,"查一下")); let id=say(text)[1..].to_owned(); let o=orders.try_recv().unwrap(); right.inspect(|a|cli.order(a,o)); id };
    let job=||right.inspect(|a|a.chat.relay.job.clone().unwrap());
    let slot=|key:u64|left.inspect(|a|a.find_key(key).unwrap());
    send("ask\nparallel Gemini,Codex\n查原因");
    drive(&job(),Instant::now());
    let peers=staged();
    assert_eq!(peers.len(),2,"两位各开一个 CLI");
    let keys=[1,2].map(|i|job().borrow().people[i].key);
    left.inspect(|a|{
        let task=peers[0].takes(a);
        assert!(task.contains("查原因"),"{task}");
        peers[1].takes(a);
    });
    for key in keys {
        assert!(matches!(job().borrow().branch(key),Some(Branch::Pending { accepted:true,.. })),"对方开工才算收下");
        let n=slot(key);
        left.inspect(|a|{ let c=a.slot(n); assert!(c.shows_cli() && c.display(false)==Change::Running && !c.busy); });
    }
    // 一位答完，一位做到一半没了：都交回去，写明没答完的原因。
    left.inspect(|a|{ peers[0].says(a,"先看了缓存\n\n","原因是缓存没清",true); peers[1].dies(a); });
    let n=slot(keys[0]);
    left.inspect(|a|{ let c=a.slot(n); assert!(c.errand.is_none() && c.terminal.is_some() && !c.unread,"做完 CLI 留着，交回去的不算未读"); });
    drive(&job(),Instant::now());
    drive(&job(),Instant::now());
    let text=say("poll -");
    assert!(text.contains("原因是缓存没清") && text.contains("没有答完") && text.contains("CLI 没了"),"{text}");
    drive(&job(),Instant::now());
    assert!(job().borrow().delivered && job().borrow().state==State::Ended);

    // 用户在队友的 CLI 里打断：按没答完交，已经说的照样带上。
    send("ask\none Claude\n再查一处");
    drive(&job(),Instant::now());
    let peer=staged().remove(0);
    left.inspect(|a|{ peer.takes(a); peer.says(a,"","只查到一半",false); });
    drive(&job(),Instant::now());
    let text=say("poll -");
    assert!(text.contains("只查到一半") && text.contains("被停止"),"{text}");

    // 派出去以后主对话取消了这一步，还没放进去的就不放。
    send("ask\none Codex\n不用做了");
    drive(&job(),Instant::now());
    let peer=staged().remove(0);
    right.inspect(|a|a.chat.relay.cancel());
    left.inspect(|a|{ peer.ready(a); nudge(a); });
    assert!(left.inspect(|_|peer.got()).is_empty());
    // 用户在里面写着字：等他发完，不混在一起。
    send("ask\none Codex\n接着做");
    drive(&job(),Instant::now());
    let peer=staged().remove(0);
    left.inspect(|a|{ peer.ready(a); peer.boxed(a,"我自己写的"); nudge(a); nudge(a); assert!(peer.got().is_empty()); peer.boxed(a,""); nudge(a); assert!(peer.got().is_empty(),"刚发出去，先看它有没有开始答"); nudge(a); assert!(peer.got().concat().contains("接着做")); });
}

/// 一位队长在右栏的 CLI 里，派出去的单由左栏的队友在自己的 CLI 里做。每次返回派出去的那位。
fn cli_team()->(TestWindow,Pane,Pane,impl Fn(&str)->Option<crate::window::terminal::tests::Fake>,impl Fn()->String) {
    use crate::{ask,profile::Flow,window::terminal::tests::{fake_cli,stage_clis,staged}};
    use sidebar::settings::{set,Setting};
    let (window,left,right)=setup();
    set(Setting::Mates(true,true));
    let (tx,orders)=mpsc::channel();
    let seat=Rc::new(ask::Seat::open(ask::guide(Flow::Auto,"Claude"),move |o|tx.send(o).is_ok()).unwrap());
    let cli=right.inspect(|a|{ a.chat.access=Permission::Full; a.chat.flow=Some(Flow::Auto); fake_cli(a) });
    stage_clis();
    let desk=seat.clone();
    let send=move |text:&str|{
        // 写着「接着问」的交给上次那位。
        let follow=text.starts_with("接着问");
        right.inspect(|a|cli.ask(a,if follow { "接着问刚才那位" } else { "查一下" }));
        assert!(ask::say(seat.pass(),&format!("ask\none Codex{}\n{text}",if follow { " follow" } else { "" })).starts_with('+'));
        let o=orders.try_recv().unwrap();
        right.inspect(|a|cli.order(a,o));
        drive(&right.inspect(|a|a.chat.relay.job.clone().unwrap()),Instant::now());
        staged().pop()
    };
    let answer=move ||{
        drive(&right.inspect(|a|a.chat.relay.job.clone().unwrap()),Instant::now());
        let text=ask::say(desk.pass(),"poll -");
        drive(&right.inspect(|a|a.chat.relay.job.clone().unwrap()),Instant::now());
        text
    };
    (window,left,right,send,answer)
}

#[test]
fn a_task_put_into_a_cli_is_never_sent_over_the_users_words_or_twice() {
    use crate::window::terminal::tests::{by_hand,nudge,wait_long};
    let (_window,left,right,send,answer)=cli_team();
    let member=||right.inspect(|a|a.chat.relay.job.as_ref().unwrap().borrow().people[1].key);
    let accepted=||right.inspect(|a|a.chat.relay.job.as_ref().unwrap().borrow().state==State::Received);
    let gone=|key:u64|left.inspect(|a|a.slot(a.find_key(key).unwrap()).errand.is_none());

    // 任务书刚放进去，用户自己按了回车：不再替他按，也认得出这一问就是派来的。
    let peer=send("第一件事，查清楚缓存为什么没清").unwrap();
    let key=member();
    left.inspect(|a|{
        peer.ready(a);
        nudge(a);
        assert!(peer.got().concat().contains("第一件事"));
        by_hand(a,key);
        peer.boxed(a,"[Pasted text #1 +9 lines]");
        for _ in 0..4 { nudge(a); }
        assert!(peer.got().is_empty(),"用户动过的不替他按回车");
        peer.boxed(a,"");
        nudge(a);
        assert!(peer.got().is_empty(),"刚空出来，先看它有没有开始做，不急着再放");
        peer.answers(a,"先用中文说。〔工作台派单〕第一件事，查清楚缓存为什么没清","不相干");
    });
    assert!(!gone(key) && !accepted(),"开头对不上的不算");
    // 用户问的是别的事：等它答完，再把任务书放一遍，发出去也只有一次。
    let text=left.inspect(|a|peer.takes(a));
    assert!(text.contains("第一件事"));
    assert!(accepted());
    left.inspect(|a|peer.says(a,"","缓存在退出时清",true));
    assert!(answer().contains("缓存在退出时清") && gone(key));

    // 用户按了回车，问的正是这份任务书：直接算它收下，不放第二遍。
    let peer=send("第二件事，看看日志").unwrap();
    let key=member();
    let text=left.inspect(|a|{
        peer.ready(a);
        nudge(a);
        let text=peer.got().concat();
        by_hand(a,key);
        let task=text.trim_start_matches("\x1b[200~").trim_end_matches("\x1b[201~").to_owned();
        peer.answers(a,&task,"日志正常");
        for _ in 0..3 { nudge(a); }
        assert!(peer.got().is_empty());
        task
    });
    assert!(text.contains("第二件事") && answer().contains("日志正常") && gone(key));

    // 框里一直是用户自己写的字：不混进去，等够了如实交回，字也不动。
    let peer=send("第三件事").unwrap();
    let key=member();
    left.inspect(|a|{ peer.ready(a); peer.boxed(a,"我还没写完"); nudge(a); assert!(!a.slot(a.find_key(key).unwrap()).errand.is_none()); wait_long(a); assert!(peer.got().is_empty()); });
    let text=answer();
    assert!(gone(key) && text.contains("没有答完") && text.contains("有没发的字"),"{text}");
    left.inspect(|a|assert_eq!(a.slot(a.find_key(key).unwrap()).cli_unsent(),"我还没写完"));

    // 认不出输入框，或按了回车它一直不动，都不让主对话干等。
    let peer=send("第四件事").unwrap();
    left.inspect(|a|{ peer.ready(a); peer.screen(a,"\x1b[2J\x1b[H整页的面板"); nudge(a); assert!(peer.got().is_empty()); wait_long(a); });
    assert!(answer().contains("认不出"));
    let peer=send("第五件事").unwrap();
    left.inspect(|a|{
        peer.ready(a);
        nudge(a);
        peer.boxed(a,"[Pasted text #1 +9 lines]");
        nudge(a);
        nudge(a);
        assert!(peer.got().concat().ends_with('\r'));
        peer.boxed(a,"");
        wait_long(a);
    });
    assert!(answer().contains("没看到它开始做"));
}

#[test]
fn a_cli_closed_by_the_user_hands_the_step_back_and_a_question_in_it_reaches_the_lead() {
    use crate::window::terminal::tests::{nudge,staged};
    let (_window,left,right,send,answer)=cli_team();
    // 还没放进去就被用户关了：不偷偷重开，如实交回。
    let peer=send("第一件事").unwrap();
    left.inspect(|a|{ peer.ready(a); peer.dies(a); });
    assert!(staged().is_empty() && answer().contains("CLI 没了"));
    let peer=send("第二件事").unwrap();
    let key=right.inspect(|a|a.chat.relay.job.as_ref().unwrap().borrow().people[1].key);
    // 刚打开就停在信任目录之类的问题上：主对话那边看得到是谁在等，点过去就是它。
    left.inspect(|a|peer.wait(a));
    right.inspect(|a|{
        let item=a.chat.relay.attention(a.chat.key).expect("主对话要看得到");
        assert_eq!(item.session,key);
        assert!(matches!(a.chat.display(false),Change::Request(..)));
    });
    let target=right.inspect(|a|{ let kind=a.chat.display(false); sidebar::Target::display(a.hwnd,&a.chat,kind) });
    sidebar::visit_request(target.pane,target.session,target.turn,target.request.unwrap()).unwrap();
    let pane=if left.inspect(|a|a.find_key(key).is_some()) { left } else { right };
    pane.inspect(|a|{ assert_eq!(a.chat.key,key); assert!(a.cli_visible() && a.info.is_empty(),"{}",a.info); });
    pane.inspect(|a|{ peer.ready(a); nudge(a); assert!(peer.got().concat().contains("第二件事")); });
    let lead=[left,right].into_iter().find(|p|p.inspect(|a|a.find_key(key).is_none())).unwrap();
    lead.inspect(|a|assert!(a.chat.relay.attention(a.chat.key).is_none(),"答过就撤掉"));
}

#[test]
fn a_teammate_asked_again_uses_the_new_model_and_a_cli_that_never_opens_is_reported() {
    use crate::window::terminal::tests::{nudge,open_forever,staged};
    let (_window,left,right,send,answer)=cli_team();
    let peer=send("## **第一件事**：查 `a.rs`").unwrap();
    let key=right.inspect(|a|a.chat.relay.job.as_ref().unwrap().borrow().people[1].key);
    assert_eq!(right.inspect(|a|a.chat.relay.title().map(str::to_owned)).as_deref(),Some("派单 · 第一件事：查 a.rs"));
    left.inspect(|a|{ peer.takes(a); peer.says(a,"","做完了",true); });
    assert!(answer().contains("做完了"));
    // 还是这一位、型号没变：直接在开着的 CLI 里接着做。
    assert!(send("接着问第二件事").is_none());
    left.inspect(|a|{ let text=peer.takes(a); assert!(text.contains("第二件事")); peer.says(a,"","也做完了",true); });
    assert!(answer().contains("也做完了"));
    // 换了型号：先关掉，这一步在新开的里面做。
    left.inspect(|a|{ let n=a.find_key(key).unwrap(); let m=&mut a.slot_mut(n).meter; m.loading=true; m.next=Some(crate::codex::usage::Settings { model:"gpt-new".into(),effort:"low".into() }); });
    assert!(send("接着问第三件事").is_none());
    left.inspect(|a|{ assert_eq!(peer.got().last().map(String::as_str),Some("关闭")); peer.closes(a); });
    let next=staged().pop().expect("要接着开");
    left.inspect(|a|{ let n=a.find_key(key).unwrap(); assert!(!a.slot(n).meter.loading,"打开 CLI 会断开查型号的连接，不能一直写着正在读取"); });
    left.inspect(|a|{ let text=next.takes(a); assert!(text.contains("第三件事")); next.says(a,"","第三件也好了",true); });
    assert!(answer().contains("第三件也好了"));
    // 框里留着用户没发的字的那位不再接活，免得混在一起。
    left.inspect(|a|next.boxed(a,"我想补一句"));
    let latest=right.inspect(|a|a.chat.relay.job.as_ref().unwrap().borrow().id.clone());
    left.inspect(|a|{ let n=a.find_key(key).unwrap(); assert!(!archive::reusable(a,a.slot(n),&latest)); });

    // CLI 一直停在打开中：等够了交回，不让主对话干等。
    let _stuck=send("第四件事").unwrap();
    left.inspect(|a|{ nudge(a); open_forever(a); });
    let text=answer();
    assert!(text.contains("没有答完") && text.contains("一直没打开"),"{text}");
}

#[test]
fn a_chain_from_the_chat_runs_in_two_clis_and_can_go_back_to_the_chat() {
    use crate::window::terminal::tests::{stage_clis,staged};
    use sidebar::settings::{set,Setting};
    let (_window,left,right)=setup();
    set(Setting::Mates(false,true));
    stage_clis();
    let (owner,events,first)=Client::local_queue();
    right.inspect(|a|{
        a.chat.access=Permission::Full;
        a.chat.client=Some(owner);
        a.draft.replace("让 Gemini 实现，让 Claude 复核");
        a.submit(a.hwnd);
    });
    let text=first().unwrap();
    let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
    done(right,&events,&format!("DECKLINE_DISPATCH {nonce} chain Gemini,Claude write\nGemini 实现。Claude 只看不改，独立复核实际改动。"));
    let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
    assert!(job.borrow().cli);
    drive(&job,Instant::now());
    let one=staged().remove(0);
    left.inspect(|a|{ one.takes(a); one.says(a,"","已经改好 a.rs",true); });
    assert_eq!(job.borrow().step,Step::Review);
    drive(&job,Instant::now());
    let two=staged().remove(0);
    let text=left.inspect(|a|two.takes(a));
    assert!(text.contains("已经改好 a.rs"),"下一位看得到上一位的答复：{text}");
    left.inspect(|a|two.says(a,"","复核通过",true));
    assert_eq!(job.borrow().step,Step::Report);
    drive(&job,Instant::now());
    let report=first().unwrap();
    assert!(report.contains("复核通过") && report.contains("已经改好 a.rs"),"汇总照旧发到聊天：{report}");
}

#[test]
fn a_teammate_that_stops_halfway_still_hands_back_what_it_wrote_and_why() {
    use crate::{ask,operation::{Operation,State as Step},profile::Flow};
    let (_window,left,right)=setup();
    let (tx,orders)=mpsc::channel();
    let seat=ask::Seat::open(ask::guide(Flow::Auto,"Claude"),move |o|tx.send(o).is_ok()).unwrap();
    let say=|text:&str|ask::say(seat.pass(),text);
    let cli=right.inspect(|a|{ a.chat.access=Permission::Full; a.chat.flow=Some(Flow::Auto); crate::window::terminal::tests::fake_cli(a) });
    let send=|text:&str|{ right.inspect(|a|cli.ask(a,"查一下")); let id=say(text)[1..].to_owned(); let o=orders.try_recv().unwrap(); right.inspect(|a|cli.order(a,o)); id };
    let job=||right.inspect(|a|a.chat.relay.job.clone().unwrap());
    // 给第 i 位队友接上模拟客户端，任务照真实流程发出。
    let plug=|i:usize|{
        let (client,events,sent)=Client::local_queue();
        let addr=job().borrow().people[i];
        left.inspect(|a|{ let n=addr.locate(a).unwrap(); a.select_slot_quietly(n); a.chat.client=Some(client); });
        drive(&job(),Instant::now());
        (events,sent().unwrap())
    };
    let run=|events:&mpsc::Sender<Event>,list:Vec<Event>|{ for e in list { events.send(e).unwrap(); } left.inspect(|a|a.poll(a.hwnd)); };
    let tool=|state|{ let mut op=Operation::local("t","run_command","运行命令 Get-ChildItem".into(),state,"",""); if state==Step::Declined { op.title="已拒绝 · 运行命令 Get-ChildItem".into(); } Event::Tool(op) };

    // 写了一半断掉：工具前后的话都交回，写明原因。
    let exe=std::env::current_exe().unwrap().to_str().unwrap().to_owned();
    let id=send(&format!("ask readonly 1\n{exe}\none Codex\n查原因"));
    let (events,sent)=plug(1);
    assert!(sent.contains(&format!("只能读〕\n{exe}")),"{sent}");
    let member=job().borrow().people[1].key;
    left.inspect(|a|assert_eq!(a.chat.relay.files(member),[exe.clone()]));
    run(&events,vec![Event::Running,Event::Text("先看了入口。".into()),tool(Step::Running),tool(Step::Passed),Event::Text("第一处在缓存".into()),Event::Failed("Gemini 已达到本轮上限".into())]);
    let text=say("poll -");
    assert!(text.starts_with("D队友没做完") && text.contains("没有答完，可能不全 的回复〕\n原因：Gemini 已达到本轮上限\n\n先看了入口。\n\n第一处在缓存"),"{text}");
    assert!(job().borrow().state==State::Ended && !job().borrow().delivered && ask::taken(&id)==Some(true));
    left.inspect(|a|assert!(a.chat.relay.files(member).is_empty(),"任务结束以后不再放行"));

    // 用户拒绝过一次操作：不算完成，后一位不开工，答复照样交回。
    send("ask\nchain Codex,Claude\n先改再审");
    let (events,_)=plug(1);
    run(&events,vec![Event::Running,Event::Text("入口在 main。".into()),tool(Step::Running),tool(Step::Declined),Event::Text("命令没跑成，只看了代码。".into()),Event::Done]);
    let text=say("poll -");
    assert!(text.starts_with("D队友没做完：接力中断") && text.contains("原因：有操作被拒绝：运行命令 Get-ChildItem\n\n命令没跑成，只看了代码。\n\n〔答复之前它还说过〕\n入口在 main。"),"{text}");
    assert!(job().borrow().state==State::Ended && job().borrow().sends==1,"后一位没有收到任务");

    // 用户点了停止：整单结束，已经写出来的照样交回。
    send("ask\none Codex\n查一半");
    let (events,_)=plug(1);
    run(&events,vec![Event::Running,Event::Text("查到第一处".into())]);
    left.inspect(|a|{ assert!(a.chat.busy); a.submit(a.hwnd); });
    let text=say("poll -");
    assert!(text.starts_with("D队友没做完") && text.contains("原因：用户停止了这一轮\n\n查到第一处"),"{text}");
    run(&events,vec![Event::Stopped]);

    // 队长在 CLI 里换了会话：派单还在原来的页签上，答完照样交回；原来那条也收进了列表。
    let id=send("ask\none Codex\n换会话");
    let (events,_)=plug(1);
    let (lead,number)=right.inspect(|a|(a.chat.key,a.chat.number));
    let mut cli=cli;
    right.inspect(|a|{
        cli.moves(a,"11111111-2222-4333-8444-555555555555");
        assert_eq!((a.chat.key,a.chat.number),(lead,number));
        assert!(a.chat.relay.live() && a.chat.project().is_none_or(|p|p.id=="11111111-2222-4333-8444-555555555555"));
    });
    run(&events,vec![Event::Running,Event::Text("查完了".into()),Event::Done]);
    tick(right.hwnd);
    assert!(say(&format!("poll {id}")).contains("查完了"));
    tick(right.hwnd);
    assert!(job().borrow().state==State::Ended && job().borrow().delivered);
    let send=|text:&str|{ right.inspect(|a|cli.ask(a,"查一下")); let id=say(text)[1..].to_owned(); let o=orders.try_recv().unwrap(); right.inspect(|a|cli.order(a,o)); id };

    // 一个字都没写就断掉，还是算没做成，原因照给。
    send("ask\none Codex\n再查");
    let (events,_)=plug(1);
    run(&events,vec![Event::Running,Event::Failed("连接断开".into())]);
    let text=say("poll -");
    assert!(text.starts_with("F队友没做完") && text.contains("没有答完〕\n原因：连接断开"),"{text}");
    // 只读的 Claude 读不到项目外的文件，不派空单。
    say(&format!("ask readonly 1\n{exe}\none Claude\n查"));
    right.inspect(|a|cli.order(a,orders.try_recv().unwrap()));
    assert!(say("poll -").contains("只读的 Claude 读不到项目外的文件"));

    // 两位分头做，一位断掉：两份都交，断掉的写明不全。重开工作台以后也还在。
    send(&format!("ask 1\n{exe}\nparallel Codex,Claude\n分头查"));
    let shared=job();
    let saved_key;
    {
        let mut j=shared.borrow_mut();
        for i in [1,2] { j.people[i].turn=900; j.parallel.as_mut().unwrap()[i-1]=Branch::Pending { since:Instant::now(),accepted:true,warned:false }; }
        let (a,b)=(j.people[1].key,j.people[2].key);
        saved_key=a;
        j.keep_partial(a,899,"迟到的".into(),"旧的一轮".into());
        assert!(j.partial[0].is_none(),"只认这一轮");
        j.keep_partial(a,900,"超过一小时没有新进度".into(),"查到一处".into());
        j.finish(a,900,false,None);
        j.finish(b,900,true,Some("查到两处"));
    }
    shared.borrow_mut().watch=4;
    // 重开工作台再接回来，半份正文、原因、只看的限制和文件清单都在。
    let people=shared.borrow().people.clone();
    left.inspect(|a|for p in &people[1..] { let n=a.find_key(p.key).unwrap(); a.slot_mut(n).turn=900; });
    let state=park();
    for pane in [left,right] { pane.inspect(|a|for n in 0..=a.sessions.others.len() { a.slot_mut(n).relay.job=None; }); }
    resume_parked(&state);
    let shared=job();
    assert_eq!(shared.borrow().partial[0],Some(("超过一小时没有新进度".into(),"查到一处".into())));
    assert_eq!((shared.borrow().files.clone(),shared.borrow().watch),(vec![exe.clone()],4));
    // 正文已经算进答复里的，只留原因。
    shared.borrow_mut().keep_reason(saved_key);
    assert_eq!(shared.borrow().partial[0].as_ref().unwrap().1,"");
    shared.borrow_mut().partial[0].as_mut().unwrap().1="查到一处".into();
    drive(&shared,Instant::now());
    drive(&shared,Instant::now());
    let text=say("poll -");
    assert!(text.starts_with("D〔来自 Claude #") && text.contains("查到两处") && text.contains("可能不全 的回复〕\n原因：超过一小时没有新进度\n\n查到一处"),"{text}");
    // CLI 关掉、改送聊天时同样带上，不再说「只依据这一份」。
    let mut j=shared.borrow_mut();
    j.step=super::Step::Report;
    assert!(j.message(false).contains("查到一处") && !j.message(false).contains("只交接了 1/2 份"));
    drop(j);

    // 讨论到第 2 轮断掉：写明是哪一轮，上一轮的说法照样在。
    shared.borrow_mut().end("结束");
    send("ask\ndebate Codex,Claude\n选哪个");
    let shared=job();
    let mut j=shared.borrow_mut();
    let (a,b)=(j.people[1].key,j.people[2].key);
    let turn=|j:&mut Job|{ for i in [1,2] { j.people[i].turn=900; j.parallel.as_mut().unwrap()[i-1]=Branch::Pending { since:Instant::now(),accepted:true,warned:false }; } };
    turn(&mut j);
    j.finish(a,900,true,Some("选甲"));
    j.finish(b,900,true,Some("选乙"));
    assert!(j.debate_next());
    turn(&mut j);
    j.keep_partial(a,900,"连接断开".into(),"甲更".into());
    j.finish(a,900,false,None);
    j.finish(b,900,true,Some("还是乙"));
    assert!(!j.debate_next());
    let text=j.gaps();
    assert!(text.contains("第 2 轮没有答完，可能不全 的回复〕\n原因：连接断开\n\n甲更") && !text.contains("还没答完"),"{text}");
}

#[test]
fn a_group_discussion_runs_in_rounds_takes_the_users_words_and_ends_with_a_verdict() {
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    right.inspect(|a|{
        a.chat.client=Some(owner);
        a.draft.replace("让 Gemini 和 Claude 讨论");
        a.submit(a.hwnd);
    });
    let text=first().unwrap();
    let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
    done(right,&events,&format!("DECKLINE_DISPATCH {nonce} debate Gemini,Claude\n缓存放内存还是放硬盘"));
    let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
    let people=job.borrow().people.clone();
    left.inspect(|a|assert!(a.talk_open() && a.chat.relay.talk_live(a.chat.key),"开始讨论就停在群聊"));
    // 直接推进每一位的答复，走真实的分支、轮次和提示词。
    let say=|n:u64,a:&str,b:&str|{
        for (i,reply) in [(1,a),(2,b)] {
            let mut j=job.borrow_mut();
            j.people[i].turn=n;
            let key=j.people[i].key;
            j.parallel.as_mut().unwrap()[i-1]=Branch::Pending { since:Instant::now(),accepted:true,warned:false };
            assert!(j.finish(key,n,true,Some(reply)));
        }
        parallel::drive(&job,Instant::now());
    };
    let prompt=|i:usize|{ let j=job.borrow(); j.debate.as_ref().unwrap().speaker.set(i); (j.compose(false,""),j.message(true)) };
    let (sent,_)=prompt(0);
    assert!(sent.starts_with("缓存放内存还是放硬盘") && sent.contains("第 1 轮") && !sent.contains("第 2 轮"),"{sent}");
    say(501,"放内存，因为快","放硬盘，因为重启不丢");
    assert!(job.borrow().debating() && job.borrow().debate.as_ref().unwrap().rounds.len()==1);
    // 用户在群聊里插一句，下一轮两位都收到。
    left.inspect(|a|{
        a.draft.replace("重启一天只有一次");
        assert_eq!(a.plan(),crate::window::steer::Plan::Speak);
        a.send_compose();
        assert_eq!(a.draft.text(),"");
    });
    for (i,other,own) in [(0,"重启不丢","因为快"),(1,"因为快","重启不丢")] {
        let (sent,shown)=prompt(i);
        assert!(sent.starts_with("第 2 轮讨论 · 回应 ") && sent.contains(other) && !sent.contains(own) && !sent.contains("放内存还是") && sent.contains("重启一天只有一次"),"{sent}");
        assert!(sent.ends_with(crate::relay_text::SINGLE_HOP) && !shown.contains(crate::roles::mark()) && shown.contains(other));
        let back=crate::relay_text::relay_prompt(&sent).unwrap();
        assert!(back.task.unwrap().starts_with("第 2 轮讨论") && back.replies.len()==1);
        assert!(left.inspect(|a|{ let n=people[i+1].locate(a); n.is_none() || a.slot(n.unwrap()).relay.order_tag(people[i+1].key).unwrap().ends_with("-d2") }));
    }
    say(502,"放内存\n〔讨论〕坚持，有新证据","放硬盘\n〔讨论〕坚持，没有新证据");
    assert_eq!(job.borrow().debate.as_ref().unwrap().rounds.len(),2);
    // 叫停：这一轮说完就交给队长。
    left.inspect(|a|assert!(a.chat.relay.stop_talk() && a.chat.relay.talk_stopping()));
    say(503,"放内存，实测快 40 倍\n〔讨论〕坚持，有新证据","改成放内存\n〔讨论〕同意对方，没有新证据");
    {
        let j=job.borrow();
        assert!(j.debate.as_ref().unwrap().end==Some(debate::End::User) && j.step==Step::Report && !j.debating());
        let sent=j.compose(false,"");
        for want in ["实测快 40 倍","第 1 轮的方案","因为重启不丢","重启一天只有一次","由你裁决","只选一个"] { assert!(sent.contains(want),"{want}: {sent}"); }
        assert!(sent.ends_with(report_rule()) && !j.message(true).contains("由你裁决"));
        assert_eq!(j.entry.as_ref().unwrap().borrow().rounds.len(),3);
        let back=archive::Record::load(&Json::parse(&j.entry.as_ref().unwrap().borrow().save()).unwrap()).unwrap();
        assert_eq!(back.borrow().rounds,j.entry.as_ref().unwrap().borrow().rounds);
    }
    left.inspect(|a|{
        let (_,mut h)=a.chat.relay.talk_view(a.chat.key).unwrap();
        let rows=(0..h.rows.len()).map(|i|h.text(i).to_owned()).collect::<Vec<_>>();
        let at=|s:&str|rows.iter().position(|r|r.contains(s)).unwrap_or_else(||panic!("{s}: {rows:?}"));
        assert!(at("第 1 轮")<at("因为快") && at("因为快")<at("第 2 轮") && at("第 2 轮")<at("重启一天只有一次") && at("第 3 轮")<at("实测快 40 倍") && at("被对方说服")<at("你叫停了讨论"));
        assert!(rows.iter().all(|r|!r.contains("〔讨论〕")));
        a.close_drawer();
        assert!(!a.talk_open());
    });
}

#[test]
fn handoff_steps_follow_the_member_order_for_parallel_and_chain() {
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
        let job=right.inspect(|a|{
            assert_eq!(a.chat.relay.handoff_position(a.chat.key),None,"发起会话不算交接步");
            a.chat.relay.job.clone().unwrap()
        });
        let people=job.borrow().people.clone();
        left.inspect(|a|for (step,addr) in people.iter().enumerate().skip(1) {
            let n=addr.locate(a).unwrap();
            assert_eq!(a.slot(n).relay.handoff_position(addr.key),Some((step,2)),"{mode}");
        });
        right.inspect(|a|assert!(!a.chat.relay.reporting(a.chat.key)));
        job.borrow_mut().end("测试结束");
        left.inspect(|a|assert!(people[1..].iter().all(|p|a.slot(p.locate(a).unwrap()).relay.handoff_position(p.key).is_none())));
        right.inspect(|a|assert_eq!(a.chat.relay.delivered_total(),None,"中断结束不算交付"));
    }
}

#[test]
fn team_drawer_docks_or_overlays_in_every_theme_size_and_language() {
    use crate::style::{PAL,Theme,Metrics,contrast};
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    right.inspect(|a|{
        a.chat.client=Some(owner);
        a.draft.replace("让 Codex 看看这个方案，再汇总给我");
        a.submit(a.hwnd);
    });
    let text=first().unwrap();
    let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap();
    done(right,&events,&format!("DECKLINE_DISPATCH {nonce} one Codex\n仅检查方案里的接口\n{}",["第二段说明"; 60].join("\n")));
    let (worker,_reply,_second)=Client::local_queue();
    left.inspect(|a|a.chat.client=Some(worker));
    for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
        PAL.set(theme);
        // 抽屉和协作条的正文用 text，次要字与链接 ≥4.5:1。
        for bg in [PAL.panel,PAL.popup] {
            assert!(contrast(PAL.text,bg)>=7.,"{theme:?} {bg:06X}");
            for fg in [PAL.muted,PAL.link,PAL.pos,PAL.neg] { assert!(contrast(fg,bg)>=4.5,"{theme:?} {fg:06X}/{bg:06X}"); }
        }
        for large in [false,true] {
            for en in [false,true] {
                crate::language::set(en);
                for (width,docked) in [(1280,true),(1280,false),(900,false),(300,false)] {
                    // 单栏的宽窗停靠；合并窗口里的双栏一律覆盖。
                    screens::switch(if docked { screens::Mode::Chats } else { screens::Mode::Joined }).unwrap();
                    right.inspect(|a|{
                        a.fonts=Rc::new(Fonts::from_metrics(Metrics::for_size(large)).unwrap());
                        unsafe { SetWindowPos(a.hwnd,None,0,0,(width as f32*a.scale) as i32,(760.*a.scale) as i32,SWP_NOMOVE|SWP_NOZORDER).unwrap(); }
                        a.draw(a.hwnd).unwrap();
                        let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
                        let bottom=h-FOOT-a.composer(h)-a.file_bar()-a.task_bar()-a.feedback_height();
                        let bar=bottom+a.feedback_height()-toolbar::FEEDBACK;
                        a.close_drawer();
                        a.click_card(w,bar,40.,bar-a.card_height()+12.);
                        a.drawer.as_mut().unwrap().settle();
                        let frame=a.drawer_frame(w,bottom).unwrap();
                        assert_eq!(frame.docked,docked,"{w}");
                        assert!(frame.width<=440. && frame.x>=0. && frame.x+frame.width<=w+0.5,"{w} {frame:?}");
                        if docked { assert!(frame.width>=360. && w-frame.width>=820.,"停靠后正文仍有阅读宽度 {frame:?}"); }
                        a.draw(a.hwnd).unwrap();
                        let d=a.drawer.as_mut().unwrap();
                        assert!(d.title.contains(if en { "Team details" } else { "协作详情" }));
                        let rows=reader_texts(&mut d.reader);
                        assert!(rows.iter().any(|r|r==if en { "Task" } else { "任务原文" }) && rows.iter().any(|r|r=="第二段说明"),"{rows:?}");
                        assert!(rows.iter().all(|r|!r.contains(nonce)));
                        // 任务原文分区：再次切换不丢内容；滚轮只滚抽屉。
                        let [task,_]=frame.tabs();
                        a.event(a.hwnd,WM_LBUTTONDOWN,WPARAM(0),LPARAM(((task[1]+4.)*a.scale) as isize*65536+((task[0]+4.)*a.scale) as isize));
                        assert_eq!(a.drawer.as_ref().unwrap().section,crate::window::drawer::Section::Task);
                        a.draw(a.hwnd).unwrap();
                        // Esc 收起，正文焦点不受影响。
                        a.event(a.hwnd,WM_KEYDOWN,WPARAM(27),LPARAM(0));
                        assert!(a.drawer.is_none());
                        if !frame.docked {
                            a.click_card(w,bar,40.,bar-a.card_height()+12.);
                            assert!(a.drawer.is_some());
                            // 覆盖时点正文空白处收起，这次点击不传给正文。
                            let y=frame.top+20.;
                            a.event(a.hwnd,WM_LBUTTONDOWN,WPARAM(0),LPARAM((y*a.scale) as isize*65536+(4.*a.scale) as isize));
                            assert!(a.drawer.is_none(),"{w}");
                        }
                    });
                }
            }
        }
    }
    screens::switch(screens::Mode::Joined).unwrap();
    PAL.set(Theme::Warm);
    crate::language::set(false);
    right.inspect(|a|a.fonts=Rc::new(Fonts::from_metrics(crate::style::METRICS).unwrap()));
}

fn cjk(s:&str)->bool { s.chars().any(|c|('\u{4e00}'..='\u{9fff}').contains(&c)) }

/// 右栏发起「单独 Codex」派单，左栏 Codex 作为执行人；返回发起端事件、执行端收件与回复通道。
fn dispatch_one(left:Pane,right:Pane,task:&str)->(mpsc::Sender<Event>,impl Fn()->Option<String>,mpsc::Sender<Event>,impl Fn()->Option<String>) {
    let (owner,events,first)=Client::local_queue();
    right.inspect(|a|{
        a.chat.client=Some(owner);
        a.draft.replace("让 Codex 看看这个方案，再汇总给我");
        a.submit(a.hwnd);
    });
    let text=first().unwrap();
    let nonce=text.split_once("DECKLINE_DISPATCH ").unwrap().1.split_whitespace().next().unwrap().to_owned();
    done(right,&events,&format!("DECKLINE_DISPATCH {nonce} one Codex\n{task}"));
    let (worker,reply,second)=Client::local_queue();
    left.inspect(|a|a.chat.client=Some(worker));
    (events,first,reply,second)
}

fn resize(pane:Pane,width:f32) {
    pane.inspect(|a|unsafe { SetWindowPos(a.hwnd,None,0,0,(width*a.scale) as i32,(760.*a.scale) as i32,SWP_NOMOVE|SWP_NOZORDER).unwrap(); });
    pane.draw();
}

#[test]
fn batch_close_toast_and_bar_never_let_a_click_close_temporary_chats() {
    for large in [false,true] {
        for en in [false,true] {
            for width in [300.,640.,1280.] {
                let (_window,_,right)=setup();
                crate::language::set(en);
                right.inspect(|a|a.fonts=Rc::new(Fonts::from_metrics(crate::style::Metrics::for_size(large)).unwrap()));
                resize(right,width);
                let temps=right.inspect(|a|{
                    for _ in 0..5 { assert!(a.create_slot()); }
                    for n in [1,2] { a.select_slot(n); a.fresh(true); a.chat.turn=next_key(); }
                    a.slot_mut(3).busy=true;
                    a.slot_mut(4).spare.push_back(("未发".into(),Default::default()));
                    a.select_slot(0);
                    let temps=[a.slot(1).key,a.slot(2).key];
                    // 与右键菜单相同：整理后立刻尝试显示顶部提示。
                    a.close_group(a.chat.key,sessions::Close::Others);
                    a.show_header_info();
                    temps
                });
                right.draw();
                let alive=||right.inspect(|a|temps.iter().all(|&k|(0..=a.sessions.others.len()).any(|i|a.slot(i).key==k)));
                let bar=right.inspect(|a|{
                    let w=a.size.0 as f32/a.scale;
                    assert!((w-width).abs()<2.,"真实窗口宽度 {w}");
                    assert!(a.header_info.is_none(),"有确认条时不另弹提示");
                    let l=a.pending_layout(w).unwrap();
                    let text=a.sessions.pending.as_ref().unwrap().text();
                    // 说明按实测宽度换行，高度放得下全文，风险类型和保留原因都不截断。
                    let f=&a.fonts;
                    let mut m=Default::default();
                    unsafe { f.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&f.body,l.text[2],10000.).unwrap().GetMetrics(&mut m).unwrap(); }
                    assert!(l.text[3]+0.5>=m.height && m.width<=l.text[2]+0.5,"{width} {en} {large} {m:?} {l:?}");
                    assert!(text.contains(if en {"temporary chat 2"} else {"临时会话 2"}) && text.contains(if en {"running 1"} else {"运行中 1"}) && text.contains(if en {"draft 1"} else {"有草稿 1"}),"{text}");
                    assert!(l.close[0]>=8. && l.keep[0]+l.keep[2]<=w-8.);
                    // 正文让出确认条的高度。
                    assert!(a.reader.header>=l.bar[1]+l.bar[3]-0.5);
                    l
                });
                // 另有提示时排在确认条下面；点在提示上只收起提示，不传给下面的按钮。
                let toast=right.inspect(|a|{
                    a.info=if en { "Closed 1 · Kept: running 1, draft 1 · a longer notice that wraps in the narrow pane".into() } else { "已关闭 1 · 保留 运行中 1、有草稿 1 · 这是一条在窄栏里会换行的较长提示".into() };
                    a.show_header_info();
                    a.draw(a.hwnd).unwrap();
                    a.header_info_layout(a.size.0 as f32/a.scale).unwrap().1
                });
                assert!(toast[1]>=bar.bar[1]+bar.bar[3],"提示不压住确认条 {toast:?} {bar:?}");
                for msg in [WM_LBUTTONDOWN,WM_LBUTTONUP] { right.send(msg,toast[0]+toast[2]/2.,toast[1]+toast[3]/2.); }
                assert!(alive() && right.inspect(|a|a.sessions.pending.is_some() && a.header_info.is_none()));
                // 说明区空白处：吞掉，不关任何页签。
                right.send(WM_LBUTTONDOWN,bar.text[0]+4.,bar.text[1]+4.);
                assert!(alive() && right.inspect(|a|a.sessions.pending.is_some()));
                // 「保留」只收起确认条。
                right.send(WM_LBUTTONDOWN,bar.keep[0]+bar.keep[2]/2.,bar.keep[1]+bar.keep[3]/2.);
                assert!(alive() && right.inspect(|a|a.sessions.pending.is_none()));
                // 再整理一次，按真实位置点「一并关闭」：只关两个临时会话，运行中和有草稿的仍在。
                right.inspect(|a|a.close_group(a.chat.key,sessions::Close::Others));
                right.draw();
                let bar=right.inspect(|a|a.pending_layout(a.size.0 as f32/a.scale).unwrap());
                right.send(WM_LBUTTONDOWN,bar.close[0]+bar.close[2]/2.,bar.close[1]+bar.close[3]/2.);
                right.inspect(|a|{
                    assert!(a.sessions.pending.is_none());
                    assert!(temps.iter().all(|&k|(0..=a.sessions.others.len()).all(|i|a.slot(i).key!=k)));
                    assert_eq!(a.sessions.others.len(),2,"运行中和有草稿的硬保留");
                    a.fonts=Rc::new(Fonts::from_metrics(crate::style::METRICS).unwrap());
                });
            }
        }
    }
    crate::language::set(false);
}

#[test]
fn switching_language_mid_relay_still_returns_the_summary() {
    for (start_en,later_en,change_access) in [(false,true,false),(true,false,false),(false,false,true)] {
        crate::language::set(start_en);
        let (_window,left,right)=setup();
        let (events,first,reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
        crate::language::set(later_en);
        tick(right.hwnd);
        assert!(second().is_some(),"切换语言后仍发给原执行人 {start_en}");
        if change_access { right.inspect(|a|a.chat.access=if a.chat.access==Permission::Full { Permission::Read } else { Permission::Full }); }
        done(left,&reply,"接口没问题");
        tick(right.hwnd);
        if change_access {
            assert!(first().is_none(),"权限真的变了：不改投");
            right.inspect(|a|{
                let j=a.chat.relay.job.as_ref().unwrap().borrow();
                assert!(j.state==State::Ended && j.failure.is_some() && !j.delivered);
            });
            continue
        }
        assert!(first().unwrap().contains(if later_en { "Summarize the replies" } else { "请汇总" }),"汇总送回原会话 {start_en}->{later_en}");
        done(right,&events,"已经汇总");
        right.inspect(|a|{
            let rows=reader_texts(&mut a.reader);
            assert!(rows.iter().any(|r|r.starts_with(if later_en { "Team task complete · total 0m " } else { "协作完成 · 总用时 0 分 " })),"{rows:?}");
        });
    }
    crate::language::set(false);
}

#[test]
fn inline_team_block_offers_four_actions_and_narrow_bars_keep_task_and_progress() {
    let (_window,left,right)=setup();
    let (_events,_first,_reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
    tick(right.hwnd);
    second().unwrap();
    resize(right,900.);
    let points=right.inspect(|a|{
        // 回执行不再带随机任务号，入口文字随语言。
        let rows=reader_texts(&mut a.reader);
        let id=a.chat.relay.job.as_ref().unwrap().borrow().id.clone();
        assert!(rows.iter().any(|r|r.starts_with("协作 · Codex #") && r.ends_with(" · 打开会话 ›")) && rows.iter().all(|r|!r.contains(&id)),"{rows:?}");
        a.reader.relay_action_points()
    });
    assert_eq!(points.iter().map(|p|p.1).collect::<Vec<_>>(),[0,1,2,3],"正文协作块带四个操作");
    let click=|n:usize|{
        right.inspect(|a|{ a.close_drawer(); });
        right.draw();
        let (_,_,x,y)=right.inspect(|a|a.reader.relay_action_points())[n];
        right.send(WM_LBUTTONDOWN,x,y);
        right.send(WM_LBUTTONUP,x,y);
    };
    click(0);
    right.inspect(|a|assert_eq!(a.drawer.as_ref().map(|d|d.section),Some(crate::window::drawer::Section::Task)));
    click(1);
    right.inspect(|a|assert_eq!(a.drawer.as_ref().map(|d|d.section),Some(crate::window::drawer::Section::Progress)));
    let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
    click(2);
    assert!(!job.borrow().awake(),"暂停");
    right.draw();
    right.inspect(|a|assert_eq!(a.reader.action_states.values().next(),Some(&(true,true))));
    click(2);
    assert!(job.borrow().awake(),"再点继续");
    // 窄栏、英文偏大字号：底栏仍有「原文」「进度」，按实测字宽排布不裁切，点了能打开对应分区。
    for (width,en,large) in [(300.,false,false),(300.,true,true),(519.,true,true),(1280.,true,true)] {
        crate::language::set(en);
        right.inspect(|a|{ a.close_drawer(); a.fonts=Rc::new(Fonts::from_metrics(crate::style::Metrics::for_size(large)).unwrap()); });
        resize(right,width);
        let (task,progress)=right.inspect(|a|{
            let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
            let bottom=h-FOOT-a.composer(h)-a.file_bar()-a.task_bar()-toolbar::FEEDBACK;
            let bar=a.card_bar(w,bottom).unwrap();
            let (task,progress)=(bar.task.expect("原文可达"),bar.progress.expect("进度可达"));
            let f=&a.fonts;
            for (r,label) in [(task,crate::language::tr("原文","Task")),(progress,crate::language::tr("进度 ›","Progress ›"))] {
                let mut m=Default::default();
                unsafe { f.dw.CreateTextLayout(&label.encode_utf16().collect::<Vec<_>>(),&f.caption,1000.,100.).unwrap().GetMetrics(&mut m).unwrap(); }
                assert!(r[2]>=m.width+8. && r[0]>=8. && r[0]+r[2]<=w-8.,"{width} {en} {label}");
            }
            (task,progress)
        });
        right.send(WM_LBUTTONDOWN,progress[0]+progress[2]/2.,progress[1]+12.);
        right.inspect(|a|assert_eq!(a.drawer.as_ref().map(|d|d.section),Some(crate::window::drawer::Section::Progress),"{width}"));
        right.draw();
        right.send(WM_LBUTTONDOWN,task[0]+task[2]/2.,task[1]+12.);
        right.inspect(|a|{
            let d=a.drawer.as_mut().expect("点原文切到任务原文，不先收起");
            assert_eq!(d.section,crate::window::drawer::Section::Task);
            if en {
                // 英文抽屉：工作台自产的过程记录都是英文，模型与任务原文保持原样。
                let h=&mut d.reader.history;
                let labels=(0..h.rows.len()).filter(|&i|h.rows[i].kind==crate::history::Kind::Label).collect::<Vec<_>>()
                    .into_iter().map(|i|h.text(i).to_owned()).collect::<Vec<_>>();
                assert!(labels.iter().all(|l|!cjk(l)),"{labels:?}");
                assert!(labels.iter().any(|l|l.starts_with("Dispatched · Solo · Codex")),"{labels:?}");
            }
        });
    }
    right.inspect(|a|a.fonts=Rc::new(Fonts::from_metrics(crate::style::METRICS).unwrap()));
    crate::language::set(false);
    click(3);
    assert!(job.borrow().state==State::Ended,"取消后续");
    right.draw();
    right.inspect(|a|assert_eq!(a.reader.action_states.values().next(),Some(&(false,false)),"结束后暂停与取消不可用"));
}

#[test]
fn drawer_swallows_hover_and_right_clicks_and_keeps_the_reading_position() {
    let (_window,left,right)=setup();
    let task=format!("仅检查方案里的接口\n{}",(0..80).map(|i|format!("第 {i} 条要求")).collect::<Vec<_>>().join("\n"));
    let (_events,_first,reply,second)=dispatch_one(left,right,&task);
    tick(right.hwnd);
    second().unwrap();
    // 背后正文铺满文件链接，抽屉覆盖在上面。
    right.inspect(|a|{ for _ in 0..30 { a.reader.append(&format!("{}\n","src/main.rs:27:3 ".repeat(12)),true); } });
    screens::switch(screens::Mode::Joined).unwrap();
    resize(right,600.);
    let open=||{
        right.inspect(|a|{ a.close_drawer(); a.open_drawer(crate::window::drawer::Section::Progress); });
        right.draw();
        right.inspect(|a|{ let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale); a.drawer_frame(w,a.drawer_bottom(h)).unwrap() })
    };
    // 滑入过程中：画在哪就点在哪，关闭按钮按偏移后的位置命中。
    let sliding=open();
    let close=sliding.close();
    right.send(WM_LBUTTONDOWN,close[0]+close[2]/2.,close[1]+close[3]/2.);
    assert!(right.inspect(|a|a.drawer.is_none()));
    right.inspect(|a|{ a.open_drawer(crate::window::drawer::Section::Progress); a.drawer.as_mut().unwrap().settle(); });
    right.draw();
    let frame=right.inspect(|a|{ let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale); a.drawer_frame(w,a.drawer_bottom(h)).unwrap() });
    assert!(!frame.docked);
    let (x,y)=right.inspect(|a|((frame.top as i32+60..frame.bottom as i32).step_by(3).find_map(|y|{
        (frame.x as i32+10..(frame.x+frame.width) as i32-10).step_by(6).find(|&x|a.reader.link_at(x as f32,y as f32).is_some()).map(|x|(x as f32,y as f32))
    })).expect("抽屉背后有正文链接"));
    // 悬停、右键、左键、双击都只给抽屉。
    right.send(WM_MOUSEMOVE,x,y);
    assert!(right.inspect(|a|a.link_tip.is_none()));
    let focus=unsafe { GetFocus() };
    right.send(WM_RBUTTONDOWN,x,y);
    right.send(WM_RBUTTONUP,x,y);
    assert_eq!(unsafe { GetFocus() },focus,"右键没有穿透到背后的链接菜单");
    right.send(WM_LBUTTONDOWN,x,y);
    right.send(WM_LBUTTONUP,x,y);
    right.inspect(|a|assert!(a.drawer.is_some() && a.reader.selected().is_empty() && a.link_press.is_none()));
    // 切到任务原文、往下读；成员答复到了，进度刷新也不跳回标题。
    let [task_tab,_]=frame.tabs();
    right.send(WM_LBUTTONDOWN,task_tab[0]+task_tab[2]/2.,task_tab[1]+task_tab[3]/2.);
    right.draw();
    let before=right.inspect(|a|{
        let d=a.drawer.as_mut().unwrap();
        d.scroll(900.);
        a.draw(a.hwnd).unwrap();
        let d=a.drawer.as_mut().unwrap();
        let top=d.top().unwrap();
        let heading=(0..top).rev().find(|&i|d.reader.history.text(i)=="任务原文").unwrap();
        (top-heading,d.reader.history.text(top).to_owned())
    });
    assert!(before.0>10,"已经往下读 {before:?}");
    done(left,&reply,"接口没问题");
    right.draw();
    right.inspect(|a|{
        let d=a.drawer.as_mut().unwrap();
        let rows=reader_texts(&mut d.reader);
        assert!(rows.iter().any(|r|r=="各步原始回复"),"进度已刷新 {rows:?}");
        let top=d.top().unwrap();
        let heading=(0..top).rev().find(|&i|d.reader.history.text(i)=="任务原文").unwrap();
        assert_eq!((top-heading,d.reader.history.text(top).to_owned()),before,"保留阅读位置");
    });
    // 覆盖模式：点正文、顶栏、底栏状态行或输入框都收起抽屉。
    for (label,point) in [("正文",(12.,frame.top+30.)),("顶栏",(12.,8.)),("底栏",(40.,0.)),("输入框",(0.,0.))] {
        right.inspect(|a|{ a.open_drawer(crate::window::drawer::Section::Progress); a.drawer.as_mut().unwrap().settle(); });
        right.draw();
        let (px,py)=right.inspect(|a|{
            let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
            match label { "底栏"=>(40.,h-FOOT+12.),"输入框"=>(w*0.4,h-FOOT-a.composer(h)/2.),_=>point }
        });
        if label=="输入框" {
            // 原生输入框：真实点击由系统把焦点交给它，父窗口收到 EN_SETFOCUS。
            let draft=right.inspect(|a|a.draft.hwnd);
            unsafe { let _=SetFocus(None); let _=SetFocus(Some(draft)); }
        } else {
            right.send(WM_LBUTTONDOWN,px,py);
            right.send(WM_LBUTTONUP,px,py);
        }
        assert!(right.inspect(|a|a.drawer.is_none()),"{label}");
    }
}

#[test]
fn delivery_facts_agree_for_oversize_late_handed_off_and_overdue_replies() {
    // 超 128 KB：回传被拦，正文回执写「超过 128 KB」，下游正文写未交接。
    {
        let (_window,left,right)=setup();
        let (_events,_first,reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
        tick(right.hwnd);
        second().unwrap();
        done(left,&reply,&"x".repeat(MAX_REPLY+1));
        left.inspect(|a|{
            let rows=reader_texts(&mut a.reader);
            assert!(rows.iter().any(|r|r.starts_with("未交接 · 回复超过 128 KB")) && rows.iter().all(|r|!r.contains("已交接")),"{rows:?}");
            assert_eq!(a.chat.outcome,Some(Change::Partial));
        });
        right.draw();
        right.inspect(|a|{
            let states=a.reader.receipt_states.values().map(|v|v.0).collect::<Vec<_>>();
            assert_eq!(states,["超过 128 KB"],"回执与抽屉同一口径");
        });
    }
    // 并行分支超过 128 KB：保留可查，但不算本步已交接。
    let mut branch=Branch::Pending { since:Instant::now(),accepted:true,warned:false };
    assert!(!branch.finish(true,Some(&"x".repeat(MAX_REPLY+1))));
    assert!(matches!(&branch,Branch::Done(text) if text.len()>MAX_REPLY));
    let mut branch=Branch::Pending { since:Instant::now(),accepted:true,warned:false };
    assert!(branch.finish(true,Some("短答复")));
    // 下游已交接、等待汇总：标签与侧栏写「已交接」，不再是运行中。
    {
        let (_window,left,right)=setup();
        let (_events,_first,reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
        tick(right.hwnd);
        second().unwrap();
        left.inspect(|a|assert_eq!(a.chat.display(false),Change::Running));
        done(left,&reply,"接口没问题");
        left.inspect(|a|{
            assert!(a.chat.relay.live());
            assert_eq!(a.chat.display(false),Change::Session("已交接"));
            assert_eq!(Change::Session("已交接").label().0,"已交接 ✓");
        });
    }
    // 取消后续后才到的回复：可查阅，但不亮普通未读、不算完成。
    {
        let (_window,left,right)=setup();
        let (_events,_first,reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
        tick(right.hwnd);
        second().unwrap();
        right.inspect(|a|a.chat.relay.cancel());
        left.inspect(|a|{ assert!(a.create_slot()); });
        left.inspect(|a|{
            let worker=a.sessions.others.iter().position(|c|c.busy).unwrap();
            a.select_slot(worker);
            a.select_slot(0);
        });
        let n=left.inspect(|a|(0..=a.sessions.others.len()).find(|&i|a.slot(i).busy).unwrap());
        left.inspect(|a|{ assert!(!a.slot(n).active); });
        for event in [Event::Running,Event::Text("迟到的答复".into()),Event::Done] { reply.send(event).unwrap(); }
        left.inspect(|a|a.poll(a.hwnd));
        left.inspect(|a|{
            let c=a.slot(n);
            assert!(!c.unread,"迟到回复不亮普通未读绿点");
            assert_eq!(c.outcome,Some(Change::Session("迟到回复")));
            assert_ne!(c.display(false),Change::Unread);
            let rows=(0..c.parked.history.rows.len()).map(|i|c.parked.history.rows[i].text.clone()).collect::<Vec<_>>();
            assert!(rows.iter().any(|r|r.contains("迟到的答复")),"仍可查阅 {rows:?}");
            assert!(rows.iter().any(|r|r.starts_with("协作已结束 · 回复未回传")),"{rows:?}");
        });
        assert!(!sidebar::queued_notices().contains(&Change::Done));
    }
    // 后台超时：延迟提醒进入桌面通知队列，处理后失效。
    {
        let (_window,left,right)=setup();
        let (_events,_first,_reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
        tick(right.hwnd);
        second().unwrap();
        left.inspect(|a|assert!(a.create_slot()));
        let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
        job.borrow_mut().since=Instant::now()-Duration::from_secs(150);
        tick(right.hwnd);
        assert!(job.borrow().warned);
        assert!(sidebar::queued_notices().contains(&Change::Delayed),"{:?}",sidebar::queued_notices());
        left.inspect(|a|{ let n=(0..=a.sessions.others.len()).find(|&i|a.slot(i).relay.live()).unwrap(); assert!(a.slot(n).relay.overdue(a.slot(n).key,a.slot(n).turn)); });
    }
}

#[test]
fn restored_relay_keeps_its_real_start_time_and_old_records_do_not_fake_it() {
    for old in [false,true] {
        let (_window,left,right)=setup();
        left.inspect(|a|assert!(a.create_slot()));
        sample_progress(left,right);
        left.inspect(|a|a.slot_mut(0).busy=true);
        right.inspect(|a|{
            let mut j=a.chat.relay.job.as_ref().unwrap().borrow_mut();
            j.started=Some(now_ms()-125_000);
        });
        let mut parked=park();
        assert!(parked.contains(r#""started":"#));
        if old { parked=parked.split(r#","started":"#).next().unwrap().to_owned()+"}\n]"; }
        for pane in [left,right] {
            pane.inspect(|a|for n in 0..=a.sessions.others.len() { a.slot_mut(n).relay.job=None; a.slot_mut(n).key=next_key(); });
        }
        resume_parked(&parked);
        right.inspect(|a|{
            let job=a.chat.relay.job.clone().expect("恢复派单");
            {
                let mut j=job.borrow_mut();
                if old { assert!(j.started.is_none()); } else { assert!(j.begun.elapsed().as_secs()>=124,"延续真实开始时间"); }
                j.delivered=true;
                j.state=State::Ended;
            }
            match a.chat.relay.delivered_total() {
                Some(Some(total)) if !old=>assert!(total>=124.),
                Some(None) if old=>{}
                other=>panic!("{old} {other:?}"),
            }
        });
    }
}

/// 左栏两位并行成员、右栏发起人的三路本地队列。返回任务、各自回复通道与收件。
#[allow(clippy::type_complexity)]
fn launch_parallel(left:Pane,right:Pane)->(Shared,Address,Address,mpsc::Sender<Event>,impl Fn()->Option<String>,mpsc::Sender<Event>,mpsc::Sender<Event>) {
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
    // 与自然语言派单新建成员时一样，发起会话留存协作记录并在正文写回执。
    right.inspect(|a|{ a.chat.relay.track(&job); let a=&mut *a; a.chat.relay.markers(&mut a.reader,true); });
    assert!(origin().is_some());
    done(right,&first_events,"第一条");
    tick(right.hwnd);
    assert!(peer().is_some() && last().is_some());
    // 两位成员都不在前台阅读，后台提醒才会入队。
    left.inspect(|a|assert!(a.create_slot()));
    (job,worker,extra,first_events,origin,second_events,third_events)
}

/// 成员会话正文的全部行，不论它当前是否在前台。
fn member_rows(a:&App,key:u64)->Vec<String> {
    let n=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==key).unwrap();
    let r=if a.slot(n).active { &a.reader } else { &a.slot(n).parked };
    r.history.rows.iter().map(|row|row.text.clone()).collect()
}

fn member_display(left:Pane,key:u64)->Change {
    left.inspect(|a|{ let n=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==key).unwrap(); a.slot(n).display(false) })
}

fn receipts(right:Pane)->Vec<&'static str> {
    right.draw();
    right.inspect(|a|{
        let mut rows=a.reader.receipt_states.iter().map(|(&row,v)|(row,v.0)).collect::<Vec<_>>();
        rows.sort();
        rows.into_iter().map(|v|v.1).collect()
    })
}

#[test]
fn task_review_joins_both_members_and_the_final_owner_without_losing_turns() {
    let (_window,left,right)=setup();
    let (job,_,_,first,origin,second,third)=launch_parallel(left,right);
    let edit=|name:&str|Event::Patch(crate::patch::file_patch(name,None,"new").unwrap());
    let usage=|n|Event::Usage(crate::codex::usage::Usage { total:Some(n),..Default::default() });
    second.send(usage(30)).unwrap();
    third.send(usage(70)).unwrap();
    second.send(edit("two.txt")).unwrap();
    done(left,&second,"完成");
    third.send(edit("three.txt")).unwrap();
    done(left,&third,"完成");
    for _ in 0..3 { tick(right.hwnd); }
    assert!(origin().is_some());
    first.send(edit("one.txt")).unwrap();
    done(right,&first,"汇总");
    assert!(job.borrow().state==State::Ended);
    right.inspect(|a|{
        let entries=a.chat.meter.report.rows(true);
        assert!(entries[0].1.starts_with("100 Token"),"{entries:?}");
        assert!(entries[1].1.contains("2/4"));
        let patch=a.chat.review_patch().unwrap();
        for file in ["one.txt","two.txt","three.txt"] { assert!(patch.contains(file),"{patch}"); }
        assert!(a.chat.patch.contains("one.txt") && !a.chat.patch.contains("two.txt"));
        assert!(a.reader.patches.values().any(|p|p.contains("three.txt")));
    });
}

#[test]
fn stage5_overlapping_writes_warn_once_across_panes_and_clear_after_completion() {
    use crate::operation::{Operation,State};
    let (_window,left,right)=setup();
    let (first,events,_)=Client::local_queue();
    let (second,other,_)=Client::local_queue();
    let path=left.inspect(|a|{
        a.chat.client=Some(first);
        a.chat.busy=true;
        a.directory.join("src/main.rs").to_string_lossy().into_owned()
    });
    right.inspect(|a|{ a.chat.client=Some(second); a.chat.busy=true; });
    let send=|p:Pane,tx:&mpsc::Sender<Event>,id:&str,file:&str,state|{
        tx.send(Event::Tool(Operation::local(id,"Edit","修改文件".into(),state,file,""))).unwrap();
        p.inspect(|a|a.poll(a.hwnd));
    };
    let warnings=||right.inspect(|a|a.reader.history.rows.iter().filter(|r|r.text.contains("同时修改")).count());
    send(left,&events,"a",&path,State::Running);
    send(right,&other,"b","other/main.rs",State::Running);
    assert_eq!(warnings(),0);
    send(right,&other,"c","src/MAIN.rs",State::Running);
    send(right,&other,"c","src/MAIN.rs",State::Running);
    assert_eq!(warnings(),1);
    send(left,&events,"a",&path,State::Passed);
    send(right,&other,"d","src/main.rs",State::Running);
    assert_eq!(warnings(),1);
}

#[test]
fn stage5_takeover_menu_opens_a_draft_and_strips_dispatch_instructions() {
    let (_window,left,_)=setup();
    let (client,events,receive)=Client::local_queue();
    left.inspect(|a|{
        a.chat.client=Some(client);
        a.draft.replace("复核昨天的改动");
        a.submit(a.hwnd);
        assert!(receive().is_some());
    });
    running(left,&events);
    events.send(Event::Text("DECKLINE_DISPATCH invalid one Gemini".into())).unwrap();
    events.send(Event::Failed("用量受限".into())).unwrap();
    left.inspect(|a|{ a.poll(a.hwnd); });
    left.draw();
    open(left.hwnd);
    for index in [1,0] {
        let frame=unsafe { GetAncestor(left.hwnd,GA_ROOT) };
        let menu=unsafe { FindWindowExW(Some(frame),None,w!("DecklineProjectMenu"),windows::core::PCWSTR::null()).unwrap() };
        let y=(((61+index*32) as f32+super::super::sidebar::menu::active_y())*unsafe { GetDpiForWindow(menu) } as f32/96.).round() as i32;
        let x=(super::super::sidebar::menu::active_x()*unsafe { GetDpiForWindow(menu) } as f32/96.).round() as i32;
        unsafe { SendMessageW(menu,WM_LBUTTONDOWN,None,Some(LPARAM(((y<<16)|x) as isize))); }
    }
    left.inspect(|a|{
        assert_eq!(a.chat.agent(),"Claude");
        assert!(a.draft.text().contains("复核昨天的改动") && !a.draft.text().contains("DECKLINE_DISPATCH"));
        assert!(!a.chat.busy && receive().is_none());
    });
}

#[test]
fn stage5_takeover_preserves_mode_input_and_waits_for_manual_send() {
    let (_window,left,right)=setup();
    for (pane,agent,access) in [(left,"Claude",Permission::Review),(right,"Gemini",Permission::Read)] {
        let (client,events,receive)=Client::local_queue();
        let addr=pane.inspect(|a|{
            a.chat.client=Some(client);
            a.chat.access=access;
            a.draft.replace("核对分支，不要提交");
            a.submit(a.hwnd);
            assert!(receive().is_some());
            let addr=Address::at(a,&a.chat);
            assert!(menu::takeover(a,addr,agent).is_err());
            addr
        });
        running(pane,&events);
        events.send(Event::Text("已经核对第一项".into())).unwrap();
        events.send(Event::Failed("额度用完".into())).unwrap();
        pane.inspect(|a|{
            a.poll(a.hwnd);
            a.draft.replace("还在写的问题");
            menu::takeover(a,addr,agent).unwrap();
            assert_eq!(a.chat.agent(),agent);
            assert_eq!(a.chat.access,access);
            assert!(!a.chat.busy && a.chat.turn==0 && receive().is_none());
            let draft=a.draft.text();
            assert!(draft.contains("核对分支，不要提交") && draft.contains("已经核对第一项") && !draft.contains("DECKLINE_DISPATCH"),"{draft}");
            assert!(menu::takeover(a,addr,agent).is_err());
            assert_eq!(a.slot(addr.locate(a).unwrap()).draft,"还在写的问题");
        });
    }
}

#[test]
fn replacement_menu_requires_confirmation_and_preserves_order_tags_and_history() {
    let (_window,left,right)=setup();
    let (job,_,_,_,origin,second,third)=launch_parallel(left,right);
    let old=job.borrow().people[1];
    job.borrow_mut().ordered=true;
    let before=left.inspect(|a|a.slot(old.locate(a).unwrap()).relay.order_tag(old.key).unwrap());
    second.send(Event::Failed("额度已用尽".into())).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    done(left,&third,"有效答卷");
    tick(right.hwnd);
    assert!(job.borrow().state==State::Partial);
    right.draw();
    open(right.hwnd);
    let click=|index:i32|{
        let frame=unsafe { GetAncestor(right.hwnd,GA_ROOT) };
        let menu=unsafe { FindWindowExW(Some(frame),None,w!("DecklineProjectMenu"),windows::core::PCWSTR::null()).unwrap() };
        let y=(((61+index*32) as f32+super::super::sidebar::menu::active_y())*unsafe { GetDpiForWindow(menu) } as f32/96.).round() as i32;
        let x=(super::super::sidebar::menu::active_x()*unsafe { GetDpiForWindow(menu) } as f32/96.).round() as i32;
        unsafe { SendMessageW(menu,WM_LBUTTONDOWN,None,Some(LPARAM(((y<<16)|x) as isize))); }
    };
    click(2);
    assert!(job.borrow().state==State::Partial && origin().is_none());
    click(2);
    let new=job.borrow().people[1];
    assert_ne!(new,old);
    let after=left.inspect(|a|a.slot(new.locate(a).unwrap()).relay.order_tag(new.key).unwrap());
    assert_ne!(before,after);
    let snapshot=right.inspect(|a|{
        assert!(a.reader.receipts.iter().any(|(&row,&(_,peer))|peer==0 && a.reader.history.text(row).contains("Claude")));
        a.chat.relay.snapshot()
    });
    let restored=Ticket::load(&Json::parse(&snapshot).unwrap());
    let entry=restored.history.last().unwrap().borrow();
    assert_eq!(entry.answers[0].agent,"Claude");
    assert_eq!(entry.answers[1].text,"有效答卷");
    assert_eq!(entry.answers[2].number,old.number);
    assert!(origin().is_none());
    job.borrow_mut().end("测试结束");
}

#[test]
fn replacement_member_keeps_every_access_level() {
    let (_window,left,_)=setup();
    left.inspect(|a|{
        for access in [Permission::Read,Permission::Review,Permission::Full] {
            for agent in ["Gemini","Claude","Codex"] {
                let c=menu::prepare(a,agent,access).unwrap();
                assert_eq!(c.access,access);
                assert_eq!(c.mode_key(),match access { Permission::Read=>"只读",Permission::Review=>"改动前询问",Permission::Full=>"完整权限" });
            }
        }
    });
}

#[test]
fn replacement_keeps_the_successful_reply_and_rejects_stale_confirmation() {
    let (_window,left,right)=setup();
    let (job,_,_,first,origin,second,third)=launch_parallel(left,right);
    second.send(Event::Failed("用量受限".into())).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    done(left,&third,"保留第三位的答卷");
    tick(right.hwnd);
    let [source,old,kept]=job.borrow().people[..] else { panic!() };
    // 模拟三张已有会话，尚未建立专用成员回执。
    job.borrow_mut().entry=None;
    job.borrow_mut().branch_notes[0].push(Note { to:Target::Next,role:1,key:old.key,step:Step::Work,sends:0,from:old.key,text:"只给原成员".into() });
    assert!(job.borrow().state==State::Partial && origin().is_none());
    let epoch=POWER_EPOCH.get();
    assert!(parallel::replace(&job,source,kept,"Claude",epoch).is_err());
    assert!(parallel::replace(&job,source,old,"Claude",epoch.wrapping_add(1)).is_err());
    // 暂停了的换不上来。
    let mut roles=crate::roles::Roles::default();
    roles[1].paused=true;
    crate::roles::save(&roles).unwrap();
    assert!(parallel::replace(&job,source,old,"Claude",epoch).is_err());
    // 派单时说了只看的、职责里只看不改的，换上来也只能看，不沿用原来那位的写权限。
    let full=|a:Address|Address { mode:"完整权限",..a };
    let can=|agent:&str|job.borrow().stand_in(full(source),full(old),agent);
    roles[1].paused=false;
    roles[2].read_only=true;
    crate::roles::save(&roles).unwrap();
    job.borrow_mut().watch=2;
    assert_eq!([can("Codex"),can("Claude"),can("Gemini")],[Permission::Full,Permission::Read,Permission::Read]);
    job.borrow_mut().watch=0;
    crate::roles::save(&Default::default()).unwrap();
    parallel::replace(&job,source,old,"Claude",epoch).unwrap();
    assert!(parallel::replace(&job,source,old,"Claude",epoch).is_err());
    let new=job.borrow().people[1];
    assert_eq!((new.agent,new.mode),("Claude",old.mode));
    left.inspect(|a|{
        assert!(!a.slot(old.locate(a).unwrap()).relay.live());
        assert_eq!(a.slot(old.locate(a).unwrap()).spare.front().unwrap().0,"只给原成员");
        assert!(a.slot(new.locate(a).unwrap()).relay.live());
    });
    assert!(matches!(job.borrow().branch(kept.key),Some(Branch::Done(s)) if s=="保留第三位的答卷"));
    assert!(origin().is_none());
    let (events,read)=left.inspect(|a|{
        let n=new.locate(a).unwrap();
        a.slot_mut(n).claude.as_mut().unwrap().local_messages()
    });
    tick(right.hwnd);
    let prompt=read().unwrap();
    assert!(prompt.contains("只核对代号") && !prompt.contains("保留第三位的答卷") && !prompt.contains("只给原成员"));
    assert_eq!(job.borrow().entry.as_ref().unwrap().borrow().answers[2].number,old.number);
    for event in [Event::Running,Event::Text("替补答卷".into()),Event::Done] { events.send(event).unwrap(); }
    left.inspect(|a|a.poll(a.hwnd));
    for _ in 0..3 { tick(right.hwnd); }
    let text=origin().unwrap();
    assert!(text.contains("保留第三位的答卷") && text.contains("替补答卷"));
    done(right,&first,"汇总完成");
    assert!(origin().is_none() && read().is_none() && job.borrow().state==State::Ended);
}

#[test]
fn stage5_parallel_failure_keeps_cause_on_correct_member_without_resending() {
    let (_window,left,right)=setup();
    let (job,_,_,_,origin,second,third)=launch_parallel(left,right);
    let first=job.borrow().people[1].seat();
    let next=job.borrow().people[2].seat();
    second.send(Event::Failed("额度已用完".into())).unwrap();
    third.send(Event::Closed("连接被重置".into())).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    for _ in 0..3 { tick(right.hwnd); }
    let j=job.borrow();
    assert!(j.state==State::Ended && j.both_failed() && origin().is_none());
    for (seat,cause) in [(first,"额度已用完"),(next,"连接被重置")] {
        assert_eq!(j.log.iter().filter(|s|s.contains(&seat) && s.contains(cause)).count(),1,"{:?}",j.log);
    }
}

#[test]
fn complete_parallel_reports_include_the_task_and_both_large_answers() {
    for (first,second) in [(26128,38224),(78000,95000)] {
        let (_window,left,right)=setup();
        let (job,_,_,events,origin,a,b)=launch_parallel(left,right);
        job.borrow_mut().question="问".repeat(1338);
        let one=format!("{}A","甲".repeat(first/3));
        let two=format!("{}B","乙".repeat(second/3));
        done(left,&b,&two);
        tick(right.hwnd);
        assert!(origin().is_none());
        done(left,&a,&one);
        for _ in 0..3 { tick(right.hwnd); }
        let report=origin().expect("两份回复必须一并送回原会话");
        assert!(report.starts_with(&"问".repeat(1338)));
        assert!(report.find(&one).unwrap()<report.find(&two).unwrap());
        assert!(report.ends_with(report_rule()));
        assert!(!job.borrow().handed(1) && !job.borrow().handed(2));
        done(right,&events,"汇总完成");
        assert!(job.borrow().handed(1) && job.borrow().handed(2));
        let saved=job.borrow().entry.as_ref().unwrap().borrow().save();
        let restored=archive::Record::load(&crate::json::Json::parse(&saved).unwrap()).unwrap();
        let record=restored.borrow();
        assert_eq!(record.answers[0].text,one);
        assert_eq!(record.answers[1].text,two);
        assert_eq!([record.handed(0),record.handed(1)],[Some(true);2]);
        assert!(origin().is_none());
    }
}

#[test]
fn parallel_replies_over_the_combined_limit_are_received_not_handed_off_until_selected() {
    for english in [false,true] {
        crate::language::set(english);
        let tr=crate::language::tr;
        let (_window,left,right)=setup();
        let (job,worker,extra,first_events,origin,second_events,third_events)=launch_parallel(left,right);
        // 每份接近回复上限，合并加上任务正文和来源后仍需选择。
        let (a,b)=("甲".repeat(MAX_REPLY/3),"乙".repeat(MAX_REPLY/3));
        done(left,&second_events,&a);
        assert_eq!(member_display(left,worker.key),Change::Session("已收到"),"另一位还没回，只是已收到");
        left.inspect(|x|{
            let rows=member_rows(x,worker.key);
            assert!(rows.iter().any(|r|r.starts_with(tr("第 1/2 步已收到回复 · 尚未交接","Step 1/2 reply received · not handed off yet"))),"{rows:?}");
            assert!(rows.iter().all(|r|!r.contains("已交接") && !r.contains("handed off ·")),"{rows:?}");
        });
        done(left,&third_events,&b);
        tick(right.hwnd);
        assert!(origin().is_none() && job.borrow().state==State::Partial,"合并超限，待发起人选择");
        for (key,step) in [(worker.key,1),(extra.key,2)] {
            assert_eq!(member_display(left,key),Change::Session("已收到"));
            assert_ne!(Change::Session("已收到").label().0,tr("已交接 ✓","Handed off ✓"));
            left.inspect(|x|{
                let rows=member_rows(x,key);
                assert!(rows.iter().any(|r|r.contains(&format!("{step}/2"))) && rows.iter().all(|r|!r.contains("已交接") && !r.contains("Handed off")),"{rows:?}");
            });
        }
        // 正文回执、底栏、抽屉同一口径：已收到、待选择，没有 ✓。
        let states=receipts(right);
        assert_eq!(states,[tr("已收到 · 待选择","Received · pick one");2],"{states:?}");
        right.inspect(|x|{
            let d=x.relay_details().unwrap();
            let mut h=d.history;
            let rows=(0..h.rows.len()).map(|i|h.text(i).to_owned()).collect::<Vec<_>>();
            assert!(rows.iter().filter(|r|r.contains(tr("已收到 · 待选择","Received · pick one"))).count()==2,"{rows:?}");
            assert!(rows.iter().all(|r|!r.contains('✓')),"{rows:?}");
        });
        // 发起人只选第 2 份：被选中的才算已交接，另一份写未选中。
        parallel::use_one(&job,1).unwrap();
        tick(right.hwnd);
        let report=origin().unwrap();
        assert!(report.contains(parallel::partial_notice()));
        assert!(report.strip_suffix(report_rule()).unwrap().ends_with(&b) && !report.contains('甲'));
        assert_eq!(member_display(left,extra.key),Change::Session("已选择"),"只进了本地队列，还没收到接收凭据");
        running(right,&first_events);
        assert_eq!(member_display(left,extra.key),Change::Session("已交接"));
        assert_eq!(member_display(left,worker.key),Change::Session("未选中"));
        assert_eq!(receipts(right),[tr("未选中 · 未交接","Not selected"),tr("已回复 ✓","Replied ✓")]);
        // 汇总交付后，按存档判断：未被选中的仍不是 ✓，存档重开也一样。
        done(right,&first_events,"完成");
        assert!(job.borrow().state==State::Ended && job.borrow().delivered);
        assert_eq!(receipts(right),[tr("已收到 · 未交接","Received · not handed off"),tr("已回复 ✓","Replied ✓")]);
        let saved=job.borrow().entry.as_ref().unwrap().borrow().save();
        assert!(saved.contains(r#""handed":[1]"#),"{saved}");
        let entry=archive::Record::load(&crate::json::Json::parse(&saved).unwrap()).unwrap();
        assert!(entry.borrow().handed(0)==Some(false) && entry.borrow().handed(1)==Some(true));
        // 旧的并行记录没有 handed 字段：不按回复长度猜测，两份都是「交接未记录」，不打勾。
        let old=archive::Record::load(&crate::json::Json::parse(&saved.replace(r#","handed":[1]"#,"")).unwrap()).unwrap();
        assert!(old.borrow().handed.is_none() && old.borrow().handed(0).is_none() && old.borrow().handed(1).is_none());
        crate::language::set(false);
    }
}

#[test]
fn parallel_timeouts_stay_valid_per_branch_and_the_desktop_title_says_still_waiting() {
    for english in [false,true] {
        crate::language::set(english);
        let tr=crate::language::tr;
        let (_window,left,right)=setup();
        let (job,worker,extra,_first,_origin,second_events,_third)=launch_parallel(left,right);
        {
            let mut j=job.borrow_mut();
            for branch in j.parallel.as_mut().unwrap() {
                let Branch::Pending { since,.. }=branch else { panic!("两位都已发出") };
                *since=Instant::now()-Duration::from_secs(150);
            }
        }
        tick(right.hwnd);
        assert!(job.borrow().parallel.as_ref().unwrap().iter().all(|b|matches!(b,Branch::Pending { warned:true,.. })));
        assert_eq!(sidebar::queued_notices().iter().filter(|c|**c==Change::Delayed).count(),2,"{:?}",sidebar::queued_notices());
        // 发出前的有效性核对：按各分支的会话与轮次，两条都仍有效。
        for addr in [worker,extra] {
            left.inspect(|a|{ let n=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==addr.key).unwrap(); assert!(a.slot(n).relay.overdue(addr.key,a.slot(n).turn)); });
        }
        let ready=sidebar::deliverable_notices();
        assert_eq!(ready.len(),2,"{ready:?}");
        for (change,title) in &ready {
            assert_eq!(*change,Change::Delayed);
            assert_eq!(title,tr("仍在等待回复","Still waiting for a reply"));
            assert!(!title.contains("失败") && !title.contains("failed"));
        }
        // 一位回复后，只撤掉它自己的提醒，另一位仍有效；轮次对不上也不算。
        done(left,&second_events,"短答复");
        left.inspect(|a|{
            let n=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==worker.key).unwrap();
            assert!(!a.slot(n).relay.overdue(worker.key,a.slot(n).turn));
            let m=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==extra.key).unwrap();
            assert!(a.slot(m).relay.overdue(extra.key,a.slot(m).turn));
            assert!(!a.slot(m).relay.overdue(extra.key,a.slot(m).turn+1));
        });
        assert_eq!(sidebar::deliverable_notices().iter().filter(|v|v.0==Change::Delayed).count(),1);
        crate::language::set(false);
    }
}

#[test]
fn inline_actions_keep_whole_labels_in_every_width_size_and_after_switching_language() {
    let (_window,left,right)=setup();
    let (_events,_first,_reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
    tick(right.hwnd);
    second().unwrap();
    let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
    // 中文起单后中途切英文、换字号和宽度，含中文偏大 300、英文偏大 380 与切换后 640。
    for (width,en,large) in [(300.,false,true),(380.,true,true),(640.,true,false),(640.,true,true),(300.,true,true),(380.,false,false),(1280.,false,true)] {
        crate::language::set(en);
        right.inspect(|a|{ a.close_drawer(); a.fonts=Rc::new(Fonts::from_metrics(crate::style::Metrics::for_size(large)).unwrap()); });
        resize(right,width);
        for paused in [false,true] {
            job.borrow_mut().paused=paused;
            right.draw();
            let (room,boxes)=right.inspect(|a|{ let f=a.fonts.clone(); a.reader.relay_action_boxes(&f) });
            assert_eq!(boxes.len(),4,"{width} {en} {large}");
            for (r,label,text) in &boxes {
                // 每个操作是一个完整矩形：容得下整段文字，不越出正文宽度，文字随当前语言。
                assert!(r[2]>=text+8.,"{width} {en} {large} {label} 给 {} 需 {text}",r[2]);
                assert!(r[0]>=0. && r[0]+r[2]<=room+0.5,"{width} {en} {large} {label} {r:?} {room}");
                assert_eq!(cjk(label),!en,"{label}");
            }
            for (k,(a,..)) in boxes.iter().enumerate() {
                for (b,..) in &boxes[k+1..] {
                    assert!(a[0]+a[2]<=b[0] || b[0]+b[2]<=a[0] || a[1]+a[3]<=b[1] || b[1]+b[3]<=a[1],"{width} {en} 不重叠 {a:?} {b:?}");
                }
            }
            // 点击与绘制共用同一组矩形：每个按钮中心和右下角内侧都落在它自己身上。
            let points=right.inspect(|a|a.reader.relay_action_points());
            assert_eq!(points.len(),4);
            for (n,&(entry,m,x,y)) in points.iter().enumerate() {
                assert_eq!(m,n);
                let r=boxes[n].0;
                right.inspect(|a|{
                    assert_eq!(a.reader.relay_action_at(x,y),Some((entry,n)),"{width} {en} 中心");
                    assert_eq!(a.reader.relay_action_at(x+r[2]/2.-2.,y+r[3]/2.-2.),Some((entry,n)),"{width} {en} {} 右下角",boxes[n].1);
                });
            }
        }
        job.borrow_mut().paused=false;
    }
    right.inspect(|a|a.fonts=Rc::new(Fonts::from_metrics(crate::style::METRICS).unwrap()));
    crate::language::set(false);
}

#[test]
fn english_views_translate_workbench_git_pauses_but_keep_model_text() {
    use crate::guard::Decision;
    for result in [Decision::Denied,Decision::TimedOut,Decision::WindowFailed] {
        let (_window,left,right)=setup();
        let (_events,_first,_reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
        tick(right.hwnd);
        second().unwrap();
        let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
        // 中文界面下发生 Git 暂停，之后切到英文。
        crate::language::set(false);
        job.borrow_mut().pause_after_git(result);
        job.borrow_mut().log.push("模型原文：保留中文".into());
        let zh=job.borrow().status();
        assert!(zh.contains("Git") && cjk(&zh),"{zh}");
        crate::language::set(true);
        let status=job.borrow().status();
        assert!(!cjk(&status) && status.contains("Git") && status.contains("paused"),"{status}");
        right.draw();
        right.inspect(|a|{
            let j=job.borrow();
            let (headline,_)=j.headline(a);
            assert!(!cjk(headline),"{headline}");
            drop(j);
            assert!(a.chat.relay.problem(a.chat.key).is_some_and(|p|!cjk(p)));
            let d=a.relay_details().unwrap();
            let mut h=d.history;
            let rows=(0..h.rows.len()).filter(|&i|h.rows[i].kind==crate::history::Kind::Label).collect::<Vec<_>>();
            let labels=rows.into_iter().map(|i|h.text(i).to_owned()).collect::<Vec<_>>();
            assert!(labels.iter().any(|l|l.starts_with("Step 1 Git")),"{labels:?}");
            // 工作台自产的过程与状态全是英文；模型原文保持原样。
            assert!(labels.iter().filter(|l|!l.starts_with("模型原文")).all(|l|!cjk(l)),"{labels:?}");
            assert!(labels.iter().any(|l|l=="模型原文：保留中文"),"{labels:?}");
        });
        // 切回中文也跟着回来。
        crate::language::set(false);
        assert!(cjk(&job.borrow().status()));
    }
}

#[test]
fn clicking_the_already_focused_input_closes_the_overlay_drawer_and_still_places_the_caret() {
    for english in [false,true] {
        crate::language::set(english);
        let (_window,left,right)=setup();
        let (_events,_first,_reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
        tick(right.hwnd);
        second().unwrap();
        screens::switch(screens::Mode::Joined).unwrap();
        resize(right,640.);
        right.inspect(|a|a.draft.replace("abcdef 第一行"));
        // 抽屉打开前输入框已持有焦点。
        unsafe { let _=SetFocus(Some(right.draft)); }
        assert_eq!(unsafe { GetFocus() },right.draft);
        let task=right.inspect(|a|{
            let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
            let bottom=h-FOOT-a.composer(h)-a.file_bar()-a.task_bar()-toolbar::FEEDBACK;
            a.card_bar(w,bottom).unwrap().task.unwrap()
        });
        right.send(WM_LBUTTONDOWN,task[0]+task[2]/2.,task[1]+12.);
        right.send(WM_LBUTTONUP,task[0]+task[2]/2.,task[1]+12.);
        right.inspect(|a|a.drawer.as_mut().expect("点原文打开抽屉").settle());
        right.draw();
        let frame=right.inspect(|a|{ let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale); a.drawer_frame(w,a.drawer_bottom(h)).unwrap() });
        assert!(!frame.docked,"640 DIP 为覆盖模式");
        assert_eq!(unsafe { GetFocus() },right.draft,"焦点仍在输入框，不会再有获得焦点通知");
        // 再点输入框：鼠标消息直接到原生子窗口，父窗口收不到这次按下。
        unsafe {
            SendMessageW(right.draft,0xb1,Some(WPARAM(0)),Some(LPARAM(0))); // EM_SETSEL 0
            let pos=SendMessageW(right.draft,0xd6,Some(WPARAM(3)),None).0 as u32; // EM_POSFROMCHAR
            let point=LPARAM(((pos>>16)<<16 | (pos&0xffff)+1) as isize);
            SendMessageW(right.draft,WM_LBUTTONDOWN,Some(WPARAM(1)),Some(point));
            SendMessageW(right.draft,WM_LBUTTONUP,Some(WPARAM(0)),Some(point));
        }
        assert!(right.inspect(|a|a.drawer.is_none()),"{english} 点已聚焦的输入框也收起覆盖抽屉");
        assert_eq!(unsafe { GetFocus() },right.draft);
        // 光标定位与文字编辑照常：按点击位置放下光标，接着输入落在那里。
        let (mut start,mut end)=(0u32,0u32);
        unsafe { SendMessageW(right.draft,0xb0,Some(WPARAM(&mut start as *mut u32 as usize)),Some(LPARAM(&mut end as *mut u32 as isize))); } // EM_GETSEL
        assert_eq!((start,end),(3,3),"{english}");
        unsafe { SendMessageW(right.draft,WM_CHAR,Some(WPARAM('Z' as usize)),Some(LPARAM(1))); }
        assert_eq!(right.inspect(|a|a.draft.text()),"abcZdef 第一行");
        // 抽屉已关时点输入框不受影响。
        unsafe { SendMessageW(right.draft,WM_LBUTTONDOWN,Some(WPARAM(1)),Some(LPARAM(0))); SendMessageW(right.draft,WM_LBUTTONUP,Some(WPARAM(0)),Some(LPARAM(0))); }
        assert!(right.inspect(|a|a.drawer.is_none()));
        crate::language::set(false);
    }
}

#[test]
fn receipt_maps_drawer_signature_and_bar_labels_are_rebuilt_only_when_something_changes() {
    let (_window,left,right)=setup();
    let (_events,_first,reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
    tick(right.hwnd);
    second().unwrap();
    right.inspect(|a|a.open_drawer(crate::window::drawer::Section::Progress));
    right.draw();
    let snapshot=|right:Pane|right.inspect(|a|(a.reader.view_key,a.drawer.as_ref().and_then(|d|d.checked),a.bar_cache.get()));
    let first=snapshot(right);
    assert!(first.0.is_some() && first.1.is_some() && first.2.is_some());
    // 什么都没变：连续重画不重算映射、不重拼签名、不重新测量底栏固定按钮。
    right.inspect(|a|{ a.reader.receipt_states.clear(); a.reader.action_states.clear(); });
    for _ in 0..3 { right.draw(); }
    assert_eq!(snapshot(right),first);
    right.inspect(|a|assert!(a.reader.receipt_states.is_empty() && a.reader.action_states.is_empty(),"未变化时沿用，不再遍历收集"));
    // 状态变化：映射与抽屉随之更新。
    done(left,&reply,"接口没问题");
    right.draw();
    let after=snapshot(right);
    assert_ne!(after.0,first.0);
    right.inspect(|a|{
        assert_eq!(a.reader.receipt_states.values().map(|v|v.0).collect::<Vec<_>>(),["已回复 ✓"]);
        assert_eq!(a.reader.action_states.len(),1);
        let d=a.drawer.as_mut().unwrap();
        let rows=(0..d.reader.history.rows.len()).map(|i|d.reader.history.text(i).to_owned()).collect::<Vec<_>>();
        assert!(rows.iter().any(|r|r=="接口没问题"),"抽屉已刷新 {rows:?}");
    });
    // 暂停、切换语言、换字号都会更新。
    let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
    job.borrow_mut().paused=true;
    right.draw();
    right.inspect(|a|assert_eq!(a.reader.action_states.values().next(),Some(&(true,true))));
    crate::language::set(true);
    right.draw();
    right.inspect(|a|assert_eq!(a.reader.receipt_states.values().map(|v|v.0).collect::<Vec<_>>(),["Replied ✓"]));
    let english=snapshot(right);
    assert_ne!(english.2.unwrap().0,after.2.unwrap().0,"底栏按新语言重新测量");
    right.inspect(|a|a.fonts=Rc::new(Fonts::from_metrics(crate::style::Metrics::for_size(true)).unwrap()));
    right.draw();
    assert_ne!(snapshot(right).2.unwrap().0,english.2.unwrap().0,"换字号重新测量");
    right.inspect(|a|a.fonts=Rc::new(Fonts::from_metrics(crate::style::METRICS).unwrap()));
    crate::language::set(false);
}

/// 协作详情抽屉里各成员一行的状态文字；协作条已收起时没有抽屉，为空。
fn drawer_members(right:Pane)->Vec<String> {
    right.inspect(|x|{
        let Some(d)=x.relay_details() else { return Vec::new() };
        let mut h=d.history;
        d.actions.iter().map(|&(row,_)|h.text(row).to_owned()).collect()
    })
}

#[test]
fn parallel_handoff_counts_only_after_the_summary_really_reaches_the_owner() {
    for english in [false,true] {
        crate::language::set(english);
        let tr=crate::language::tr;
        let received=|step:usize,tail:&str|if english { format!("Step {step}/2 reply received{tail}") } else { format!("第 {step}/2 步已收到回复{tail}") };
        let handed=|step:usize|if english { format!("Step {step}/2 handed off · took") } else { format!("第 {step}/2 步已交接 · 用时") };
        // 一、两份都能合并：合并只算「已选择」，汇总真正发出后成员正文才改成「第 N/2 步已交接」。
        {
            let (_window,left,right)=setup();
            crate::language::set(english);
            let (job,worker,extra,first_events,origin,second_events,third_events)=launch_parallel(left,right);
            done(left,&second_events,"甲答复");
            job.borrow_mut().paused=true;
            done(left,&third_events,"乙答复");
            // 暂停期间收齐并合并，汇总停在待发：不登记交接，也不改成员正文。
            tick(right.hwnd);
            assert!(origin().is_none());
            for (key,step) in [(worker.key,1),(extra.key,2)] {
                assert_ne!(member_display(left,key),Change::Session("已交接"),"{english} 未发出不能算已交接");
                left.inspect(|x|assert!(member_rows(x,key).iter().any(|r|r.starts_with(&received(step,if english { " · not handed off yet" } else { " · 尚未交接" }))),"{:?}",member_rows(x,key)));
            }
            assert!(job.borrow().entry.as_ref().unwrap().borrow().handed.as_ref().is_some_and(Vec::is_empty));
            assert!(drawer_members(right).iter().all(|r|!r.contains('✓')),"{:?}",drawer_members(right));
            assert!(receipts(right).iter().all(|r|!r.contains('✓')),"{:?}",receipts(right));
            // 继续后汇总进了本地队列：正式版要等 Host 把它交给模型，此时仍不登记交接。
            job.borrow_mut().paused=false;
            tick(right.hwnd);
            assert!(origin().is_some());
            assert!(job.borrow().entry.as_ref().unwrap().borrow().handed.as_ref().is_some_and(Vec::is_empty),"{english} 入队不等于送达");
            assert!(receipts(right).iter().all(|r|!r.contains('✓')) && drawer_members(right).iter().all(|r|!r.contains('✓')));
            for key in [worker.key,extra.key] { assert_ne!(member_display(left,key),Change::Session("已交接")); }
            // 收到本轮真实接收凭据：两位都登记为已交接，成员正文同步改写，不再与回执矛盾。
            running(right,&first_events);
            running(right,&first_events);
            assert_eq!(job.borrow().entry.as_ref().unwrap().borrow().handed.clone(),Some(vec![0,1]),"重复的接收凭据只登记一次");
            for (key,step) in [(worker.key,1),(extra.key,2)] {
                assert_eq!(member_display(left,key),Change::Session("已交接"));
                left.inspect(|x|{
                    let rows=member_rows(x,key);
                    assert!(rows.iter().any(|r|r.starts_with(&handed(step))),"{rows:?}");
                    assert!(rows.iter().all(|r|!r.contains("尚未交接") && !r.contains("not handed off yet")),"{rows:?}");
                    let n=(0..=x.sessions.others.len()).find(|&i|x.slot(i).key==key).unwrap();
                    assert!(x.slot(n).last_time.starts_with(&handed(step)),"底栏用时与正文一致 {}",x.slot(n).last_time);
                });
            }
            done(right,&first_events,"完成");
            assert_eq!(receipts(right),[tr("已回复 ✓","Replied ✓");2]);
        }
        // 二、只选一人并汇总结束：未选中的在回执、底栏成员和抽屉都不再出现 ✓，成员正文写未选中。
        {
            let (_window,left,right)=setup();
            crate::language::set(english);
            let (job,worker,extra,first_events,origin,second_events,third_events)=launch_parallel(left,right);
            // 正文派单：结束后保留各分支原文与答复，协作条和抽屉继续显示。
            job.borrow_mut().ordered=true;
            done(left,&second_events,&"甲".repeat(MAX_REPLY/3));
            done(left,&third_events,&"乙".repeat(MAX_REPLY/3));
            tick(right.hwnd);
            parallel::use_one(&job,1).unwrap();
            assert_eq!(member_display(left,extra.key),Change::Session("已选择"),"已选择，还没发出");
            assert_ne!(Change::Session("已选择").label().0,tr("已交接 ✓","Handed off ✓"));
            tick(right.hwnd);
            assert!(origin().is_some());
            done(right,&first_events,"完成");
            assert!(job.borrow().state==State::Ended && job.borrow().delivered && job.borrow().ordered);
            let j=job.borrow();
            assert_eq!(j.member(1,true).state,tr("未选中 · 未交接","Not selected"),"底栏与抽屉共用的成员状态");
            assert_eq!(j.member(2,true).state,tr("已回复 ✓","Replied ✓"));
            drop(j);
            let rows=drawer_members(right);
            assert!(rows[0].contains(tr("未选中 · 未交接","Not selected")) && !rows[0].contains('✓') && rows[1].contains('✓'),"{rows:?}");
            assert_eq!(receipts(right),[tr("已收到 · 未交接","Received · not handed off"),tr("已回复 ✓","Replied ✓")]);
            left.inspect(|x|{
                let rows=member_rows(x,worker.key);
                assert!(rows.iter().any(|r|r.starts_with(&received(1,if english { " · not selected" } else { " · 未选中 · 未交接" }))),"{rows:?}");
                assert!(member_rows(x,extra.key).iter().any(|r|r.starts_with(&handed(2))));
            });
        }
        // 三、待选择时取消后续、选中后发送失败：都不登记交接，不出现 ✓，成员正文写未交接。
        for fail in [false,true] {
            let (_window,left,right)=setup();
            crate::language::set(english);
            let (job,worker,extra,_first_events,origin,second_events,third_events)=launch_parallel(left,right);
            done(left,&second_events,&"甲".repeat(MAX_REPLY/3));
            done(left,&third_events,&"乙".repeat(MAX_REPLY/3));
            tick(right.hwnd);
            if fail {
                parallel::use_one(&job,0).unwrap();
                // 发起会话此时有未读回复，按规则不能接收：发送失败。
                right.inspect(|a|a.chat.unread=true);
                tick(right.hwnd);
                assert!(origin().is_none());
            } else {
                right.inspect(|a|a.chat.relay.cancel());
            }
            assert!(job.borrow().state==State::Ended && !job.borrow().delivered,"{fail}");
            assert!(job.borrow().entry.as_ref().unwrap().borrow().handed.as_ref().is_some_and(Vec::is_empty),"{fail}");
            let j=job.borrow();
            assert!((1..3).all(|i|!j.member(i,true).state.contains('✓')),"{fail}");
            assert!(job.borrow().unsettled.is_empty());
            drop(j);
            assert!(drawer_members(right).iter().all(|r|!r.contains('✓')),"{fail} {:?}",drawer_members(right));
            assert!(receipts(right).iter().all(|r|!r.contains('✓')),"{fail}");
            left.inspect(|x|for (key,step) in [(worker.key,1),(extra.key,2)] {
                let rows=member_rows(x,key);
                let expected=if fail && step==2 { received(2,if english { " · not selected" } else { " · 未选中 · 未交接" }) }
                    else { received(step,if english { " · not handed off ·" } else { " · 未交接 ·" }) };
                assert!(rows.iter().any(|r|r.starts_with(&expected)),"{fail} {expected} {rows:?}");
                assert!(rows.iter().all(|r|!r.contains("尚未交接") && !r.contains("not handed off yet") && !r.contains("已交接 ·")),"{rows:?}");
            });
        }
        // 四、汇总已入本地队列，但 Host 拒收：没有 Running 就失败，不能残留 ✓。
        {
            let (_window,left,right)=setup();
            crate::language::set(english);
            let (job,worker,extra,first_events,origin,second_events,third_events)=launch_parallel(left,right);
            done(left,&second_events,"甲答复");
            done(left,&third_events,"乙答复");
            tick(right.hwnd);
            tick(right.hwnd);
            assert!(origin().is_some());
            first_events.send(Event::Failed("后台拒收".into())).unwrap();
            right.inspect(|a|a.poll(a.hwnd));
            assert!(job.borrow().state==State::Ended && !job.borrow().delivered);
            assert!(job.borrow().entry.as_ref().unwrap().borrow().handed.as_ref().is_some_and(Vec::is_empty));
            assert!(receipts(right).iter().all(|r|!r.contains('✓')),"{:?}",receipts(right));
            assert!(drawer_members(right).iter().all(|r|!r.contains('✓')),"{:?}",drawer_members(right));
            for key in [worker.key,extra.key] { assert_ne!(member_display(left,key),Change::Session("已交接")); }
            left.inspect(|x|for (key,step) in [(worker.key,1),(extra.key,2)] {
                let rows=member_rows(x,key);
                assert!(rows.iter().any(|r|r.starts_with(&received(step,if english { " · not handed off ·" } else { " · 未交接 ·" }))),"{rows:?}");
                assert!(rows.iter().all(|r|!r.contains("已交接 ·") && !r.contains(&format!("Step {step}/2 handed off"))),"{rows:?}");
            });
        }
        crate::language::set(false);
    }
}

/// 成员会话休眠或已关闭时，改写请求不被吞掉：Gemini 存档标记同步改写，重开后与回执一致。
#[test]
fn retags_reach_sleeping_and_closed_members_and_their_saved_marks() {
    let (_window,left,_right)=setup();
    let zh="第 1/2 步已收到回复 · 尚未交接 · 用时 7.2s";
    let mut g=crate::gemini::Session::stamped(zh);
    assert!(g.retouch(|t|chat::retag_received(t,1,2,chat::Retag::Handed)));
    assert_eq!(g.notes(),["第 1/2 步已交接 · 用时 7.2s"]);
    assert!(!g.retouch(|t|chat::retag_received(t,1,2,chat::Retag::Handed)),"已改过的不再命中");
    // 休眠中的成员：正文没载入，留在队列，载入后再改；已载入且命中后才移出。
    let key=left.inspect(|a|{
        a.chat.cold=true;
        a.chat.last_time.clear();
        a.chat.key
    });
    RETAGS.with_borrow_mut(|l|{ l.clear(); l.push(Retarget { key,job:"J1".into(),turn:0,step:1,total:2,outcome:chat::Retag::Handed }); });
    left.inspect(apply_retags);
    assert_eq!(RETAGS.with_borrow(Vec::len),1,"休眠会话的请求不被吞掉");
    left.inspect(|a|{ a.chat.cold=false; a.chat.last_time=zh.into(); });
    left.inspect(apply_retags);
    assert!(RETAGS.with_borrow(Vec::is_empty));
    assert_eq!(left.inspect(|a|a.chat.last_time.clone()),"第 1/2 步已交接 · 用时 7.2s");
    RETAGS.with_borrow_mut(Vec::clear);
}

#[test]
fn open_drawer_follows_receipt_and_waiting_changes_and_in_place_log_rewrites() {
    for english in [false,true] {
        crate::language::set(english);
        let tr=crate::language::tr;
        let (_window,left,right)=setup();
            crate::language::set(english);
        let (_events,_first,_reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
        tick(right.hwnd);
        second().unwrap();
        right.inspect(|a|a.open_drawer(crate::window::drawer::Section::Progress));
        right.draw();
        let text=|right:Pane|right.inspect(|a|{
            let d=a.drawer.as_mut().unwrap();
            (0..d.reader.history.rows.len()).map(|i|d.reader.history.text(i).to_owned()).collect::<Vec<_>>().join("\n")
        });
        let opened=right.inspect(|a|a.drawer.as_ref().unwrap().opened);
        let before=text(right);
        assert!(before.contains(tr("待接收","Awaiting receipt")),"{before}");
        let log=right.inspect(|a|a.chat.relay.job.as_ref().unwrap().borrow().log.len());
        // 待接收 → 处理中：成员显示文字都是「运行中」，记录条数不变，只改写末行。
        left.inspect(|a|a.chat.relay.accept(a.chat.key,a.chat.turn));
        assert_eq!(right.inspect(|a|a.chat.relay.job.as_ref().unwrap().borrow().log.len()),log);
        right.draw();
        let accepted=text(right);
        assert_ne!(accepted,before,"抽屉随之刷新");
        assert!(accepted.contains(tr("已接收","Received")) && !accepted.contains(tr("待接收","Awaiting receipt")),"{accepted}");
        // 超时 → 等待响应：只有等待标记变化，也要刷新。
        let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
        job.borrow_mut().since=Instant::now()-Duration::from_secs(150);
        tick(right.hwnd);
        assert!(job.borrow().warned);
        right.draw();
        let waiting=text(right);
        assert!(waiting.contains(tr("等待响应","Waiting for response")),"{waiting}");
        // 末行原地改写同样刷新。
        let last=job.borrow().log.last().cloned().unwrap();
        *job.borrow_mut().log.last_mut().unwrap()="模型原文：原地改写的末行".into();
        right.draw();
        assert!(text(right).contains("模型原文：原地改写的末行") && !text(right).contains(&last),"{}",text(right));
        // 一直是同一个抽屉在原地替换内容，没有关掉重开、没有跳回顶部。
        right.inspect(|a|assert_eq!(a.drawer.as_ref().unwrap().opened,opened));
        crate::language::set(false);
    }
}

#[test]
fn reopened_history_translates_workbench_git_pauses_in_english_only() {
    use crate::guard::Decision;
    for result in [Decision::Denied,Decision::TimedOut,Decision::WindowFailed] {
        let (_window,left,right)=setup();
        let (_events,_first,_reply,second)=dispatch_one(left,right,"仅检查方案里的接口");
        tick(right.hwnd);
        second().unwrap();
        crate::language::set(false);
        let job=right.inspect(|a|a.chat.relay.job.clone().unwrap());
        job.borrow_mut().pause_after_git(result);
        let reason=job.borrow().git_pause.unwrap();
        job.borrow_mut().log.push("模型原文：保留中文".into());
        let guard=result.reason();
        job.borrow_mut().log.push(guard.into());
        job.borrow_mut().end("已取消后续接力，当前操作请在原会话核对");
        // 重启后只剩文字记录：用存档重建，不再有任务对象。
        right.inspect(|a|{
            let saved=a.chat.relay.snapshot();
            a.chat.relay=Ticket::load(&Json::parse(&saved).unwrap());
            assert!(a.chat.relay.job.is_none());
        });
        for english in [true,false] {
            crate::language::set(english);
            menu::open(right.hwnd);
            let (_,rows)=sidebar::menu::shown().unwrap();
            sidebar::menu::dismiss();
            let titles=rows.iter().map(|(t,_)|t.clone()).collect::<Vec<_>>();
            assert!(titles.iter().any(|t|t==menu::english_reason(reason).filter(|_|english).unwrap_or(reason)),"{english} {titles:?}");
            assert_eq!(titles.iter().any(|t|t==reason),!english,"{titles:?}");
            assert!(titles.iter().any(|t|t=="模型原文：保留中文"),"模型原文不翻译 {titles:?}");
            assert!(titles.iter().any(|t|t==guard),"守卫原始决定不变 {titles:?}");
        }
    }
    crate::language::set(false);
}

// 已有 Gemini 会话发起时交给 Host 的服务编号，就是后台保存成员时记的那个，接回比对不再错开。
#[test]
fn an_existing_gemini_chat_starts_with_the_same_service_id_it_is_parked_with() {
    let dir=std::env::temp_dir();
    let mut c=chat::Chat::new(&dir);
    c.id="slot-7".into();
    assert_eq!(parked::start_id(&c),parked::service(&c),"Codex 会话用线程编号");
    let id="0123abcd-0123-4abc-8def-0123456789ab";
    let saved=format!(r#"{{"id":"{id}","tree":"t","transport":"acp","access":"full","turns":[]}}"#);
    c.gemini=crate::gemini::Session::load(&crate::json::Json::parse(&saved).unwrap());
    assert!(c.gemini.is_some());
    assert_eq!((parked::start_id(&c).as_str(),parked::service(&c)),(id,id));
    // 新 Gemini 会话还没有服务编号：两边都为空，Host 按通配处理。
    c.gemini=crate::gemini::Session::load(&crate::json::Json::parse(r#"{"id":"","tree":"","transport":"acp","access":"read","turns":[]}"#).unwrap());
    assert_eq!((parked::start_id(&c).as_str(),parked::service(&c)),("",""));
}

/// 从两个已有会话手动发起「同时请两位回答」：没有协作记录，交接事实同样由任务自己的名单登记，
/// 汇总真正被接收后成员正文改成已交接；接收后汇总失败时，已交接的事实独立保留，不被改回未交接。
#[test]
fn parallel_from_existing_chats_registers_handoffs_without_a_record() {
    for fail_after in [false,true] {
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
        // 已有会话：不建协作记录，交接名单在任务本身。
        assert!(job.borrow().entry.is_none() && job.borrow().handed==Some(Vec::new()));
        assert!(origin().is_some());
        done(right,&first_events,"第一条");
        tick(right.hwnd);
        assert!(peer().is_some() && last().is_some());
        left.inspect(|a|assert!(a.create_slot()));
        done(left,&second_events,"甲答复");
        done(left,&third_events,"乙答复");
        tick(right.hwnd);
        tick(right.hwnd);
        assert!(origin().is_some());
        // 入队不算：仍未交接。
        assert_eq!(job.borrow().handed,Some(Vec::new()));
        for key in [worker.key,extra.key] { assert_ne!(member_display(left,key),Change::Session("已交接")); }
        running(right,&first_events);
        assert_eq!(job.borrow().handed,Some(vec![0,1]),"接收凭据到达，两位都登记");
        for key in [worker.key,extra.key] { assert_eq!(member_display(left,key),Change::Session("已交接")); }
        // 结束后标签回到普通状态，交接结果留在成员正文、回执与抽屉里。
        let check=|left:Pane|for (key,step) in [(worker.key,1),(extra.key,2)] {
            left.inspect(|x|{
                let rows=member_rows(x,key);
                assert!(rows.iter().any(|r|r.starts_with(&format!("第 {step}/2 步已交接 · 用时"))),"{rows:?}");
                assert!(rows.iter().all(|r|!r.contains("尚未交接") && !r.contains("· 未交接")),"{rows:?}");
            });
        };
        check(left);
        if fail_after {
            // 已接收后汇总失败：交接事实保留，结束时不把成员改回「未交接」。
            first_events.send(Event::Failed("汇总中断".into())).unwrap();
            right.inspect(|a|a.poll(a.hwnd));
            assert!(job.borrow().state==State::Ended && !job.borrow().delivered);
        } else {
            done(right,&first_events,"完成");
            assert!(job.borrow().state==State::Ended && job.borrow().delivered);
        }
        assert_eq!(job.borrow().handed,Some(vec![0,1]));
        let j=job.borrow();
        assert!((1..3).all(|i|j.handed(i)),"{fail_after}");
        drop(j);
        check(left);
    }
}

/// 改写请求绑定任务与轮次：同一会话同步号的两轮互不覆盖、只改各自那一行；不设条数上限；
/// 正文已载入却找不到这一轮时明确报出，休眠时留到载入后。
#[test]
fn retags_are_bound_to_their_turn_and_never_silently_dropped() {
    let (_window,left,_right)=setup();
    RETAGS.with_borrow_mut(Vec::clear);
    let held="第 1/2 步已收到回复 · 尚未交接 · 用时 1.0s";
    let key=left.inspect(|a|{
        // 同一会话先后两轮都是第 1/2 步，各自留下「尚未交接」。
        for turn in [11,12] {
            a.reader.received(Some("任务"),"Codex",&[],true);
            let ordinal=a.reader.turn_note(held,true).unwrap();
            a.chat.turn_notes.push((turn,ordinal));
        }
        a.chat.key
    });
    let request=|job:&str,turn:u64,outcome|Retarget { key,job:job.into(),turn,step:1,total:2,outcome };
    RETAGS.with_borrow_mut(|l|{
        // 大量无关请求不会挤掉本会话的请求。
        for n in 0..100 { l.push(Retarget { key:9_000_000+n,..request("X",n,chat::Retag::Handed) }); }
        l.push(request("J1",11,chat::Retag::Handed));
        l.push(request("J2",12,chat::Retag::NotHanded));
    });
    left.inspect(apply_retags);
    let labels=left.inspect(|a|{
        let h=&mut a.reader.history;
        let rows=(0..h.rows.len()).filter(|&i|h.rows[i].kind==crate::history::Kind::Label).collect::<Vec<_>>();
        rows.into_iter().map(|i|h.text(i).to_owned()).collect::<Vec<_>>()
    });
    assert!(labels.contains(&"第 1/2 步已交接 · 用时 1.0s".to_owned()),"{labels:?}");
    assert!(labels.contains(&"第 1/2 步已收到回复 · 未交接 · 用时 1.0s".to_owned()),"{labels:?}");
    assert!(labels.iter().position(|l|l.contains("已交接 ·"))<labels.iter().position(|l|l.contains("· 未交接")),"按轮次改到各自那一行 {labels:?}");
    assert_eq!(RETAGS.with_borrow(Vec::len),100,"找不到会话的请求全部留着，不截断");
    RETAGS.with_borrow_mut(Vec::clear);
    // 休眠：留着；载入后这一轮已没有可改的标记：不静默丢弃，在会话状态里报出。
    left.inspect(|a|{ a.chat.cold=true; a.chat.status.clear(); });
    RETAGS.with_borrow_mut(|l|l.push(request("J3",13,chat::Retag::Handed)));
    left.inspect(apply_retags);
    assert_eq!(RETAGS.with_borrow(Vec::len),1);
    left.inspect(|a|{ a.chat.cold=false; a.chat.last_time="第 1/2 步已收到回复 · 尚未交接 · 用时 3.0s".into(); a.chat.turn=13; });
    left.inspect(apply_retags);
    assert!(RETAGS.with_borrow(Vec::is_empty));
    left.inspect(|a|{
        assert!(a.chat.status.contains("未能写回正文"),"{}",a.chat.status);
        // 底栏时间仍同步改写，但只命中底栏不算正文已改。
        assert!(a.chat.last_time.starts_with("第 1/2 步已交接"));
    });
}

/// 发起会话空闲、只等分析复核接力里的成员时，关闭动效也按整秒刷新静默提示，
/// 满 15 秒即可见；切到其他应用时不刷新；协作条收起、正文工作行看不见时底栏优先写明静默成员。
#[test]
fn an_idle_owner_refreshes_the_quiet_member_every_second_even_without_motion() {
    use crate::window::workspace::FRONT;
    use std::time::Instant;
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    let (worker,replies,second)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(owner));
    let peer=left.inspect(|a|{ a.chat.client=Some(worker); Address::at(a,&a.chat) });
    let job=menu::begin(start(right,left),Worker::Existing(peer),false).unwrap();
    assert!(!job.borrow().direct,"分析复核接力，不是直接协作");
    assert!(first().is_some());
    done(right,&events,"请核对");
    tick(right.hwnd);
    assert!(second().is_some());
    running(left,&replies);
    crate::window::motion::enable(false);
    FRONT.set(Some(true));
    let pulses=||right.inspect(|a|a.pulse.pulses);
    tick(right.hwnd);
    let base=pulses();
    // 还没有静默成员：每次计时都不算变化，不空刷。
    tick(right.hwnd);
    tick(right.hwnd);
    assert_eq!(pulses(),base,"没有静默成员时不按 250 毫秒空刷");
    // 成员静默满 15 秒：下一次计时就刷新一次，同一秒内不重复。
    left.inspect(|a|a.chat.work.begin(Instant::now()-Duration::from_secs(16)));
    tick(right.hwnd);
    assert_eq!(pulses(),base+1,"满 15 秒刷新");
    tick(right.hwnd);
    assert_eq!(pulses(),base+1,"同一秒不重复");
    left.inspect(|a|a.chat.work.begin(Instant::now()-Duration::from_secs(18)));
    tick(right.hwnd);
    assert_eq!(pulses(),base+2,"秒数变化再刷新");
    // 切到其他应用：不刷新。
    FRONT.set(Some(false));
    left.inspect(|a|a.chat.work.begin(Instant::now()-Duration::from_secs(25)));
    tick(right.hwnd);
    assert_eq!(pulses(),base+2);
    FRONT.set(Some(true));
    // 底栏接管时用的就是这条带静默成员与秒数的工作提示。
    let line=right.inspect(|a|a.work_now(Instant::now())).unwrap();
    assert!(matches!(&line,crate::window::working::Work::Relay(_,Some(_))) && line.text().contains("秒没有新进度"),"{}",line.text());
    crate::window::motion::enable(true);
    FRONT.set(None);
    done(left,&replies,"已核对");
    tick(right.hwnd);
    assert!(first().is_some());
    done(right,&events,"已汇总");
}

/// 等用户审批或回答的成员是人在决策，不算 AI 静默：发起栏不计入静默成员，也不逐秒请求重画。
#[test]
fn a_member_awaiting_approval_is_not_counted_as_quiet() {
    use crate::window::workspace::FRONT;
    use std::time::Instant;
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    let (worker,replies,second)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(owner));
    let peer=left.inspect(|a|{ a.chat.client=Some(worker); Address::at(a,&a.chat) });
    let _job=menu::begin(start(right,left),Worker::Existing(peer),false).unwrap();
    assert!(first().is_some());
    done(right,&events,"请核对");
    tick(right.hwnd);
    assert!(second().is_some());
    running(left,&replies);
    crate::window::motion::enable(false);
    FRONT.set(Some(true));
    left.inspect(|a|a.chat.work.begin(Instant::now()-Duration::from_secs(40)));
    assert!(right.inspect(|a|quiet_member(a,Instant::now())).is_some(),"未等审批时满 15 秒算静默");
    // 成员开始等用户审批：不再算静默，秒数不再逐秒刷新。
    replies.send(Event::Request(crate::codex::Request::local_approval("1","a",true),Default::default())).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    assert!(left.inspect(|a|a.chat.awaiting()));
    left.inspect(|a|a.chat.work.begin(Instant::now()-Duration::from_secs(60)));
    assert!(right.inspect(|a|quiet_member(a,Instant::now())).is_none(),"等审批不计入静默");
    tick(right.hwnd);
    let pulses=right.inspect(|a|a.pulse.pulses);
    left.inspect(|a|a.chat.work.begin(Instant::now()-Duration::from_secs(70)));
    tick(right.hwnd);
    assert_eq!(right.inspect(|a|a.pulse.pulses),pulses,"等审批时不逐秒请求重画");
    crate::window::motion::enable(true);
    FRONT.set(None);
}

/// 旧后台不报最近事件时刻。积压的旧增量跨好几批消费时，重放保护要等全部取完才结束：
/// 某一批只是用完处理预算时不结束，余下的旧事件不能把静默清零；取完后新事件照常算进度。
#[test]
fn a_legacy_host_keeps_replay_protection_until_the_whole_backlog_is_consumed() {
    use std::time::Instant;
    let (_window,left,_right)=setup();
    left.inspect(|a|{
        let c=&mut a.chat;
        let t0=Instant::now();
        c.begin_replay(t0);
        // 第一批用完预算：不结束重放保护。
        c.heard(true,t0+Duration::from_secs(5));
        // 新后台不会走这里：没有被识别为旧后台时，取空也不结束保护，等 Quiet 校正。
        c.legacy_drained(false);
        assert!(c.replaying);
        // 第二批开始仍是旧事件。
        c.heard(true,t0+Duration::from_secs(20));
        assert_eq!(c.work.quiet(t0+Duration::from_secs(20)),Some(20),"跨批的旧事件不算新进度");
        // 旧后台积压全部取完：结束保护，之后的新事件算进度。
        c.legacy_drained(true);
        assert!(!c.replaying);
        c.heard(true,t0+Duration::from_secs(25));
        assert!(c.work.quiet(t0+Duration::from_secs(25)).is_none());
    });
}

/// 接回后台任务时，Host 重放的旧事件不算新进度；重放结束收到真实最近事件时刻后才校正，之后的新事件照常计入。
#[test]
fn replayed_events_are_not_new_progress_until_the_host_reports_the_last_real_event() {
    use std::time::Instant;
    let (_window,left,_right)=setup();
    left.inspect(|a|{
        let c=&mut a.chat;
        let t0=Instant::now();
        c.begin_replay(t0);
        // 重放积压跨批，20 秒后才消费完：仍按接回时刻计，不算新进度。
        c.heard(true,t0+Duration::from_secs(10));
        c.heard(true,t0+Duration::from_secs(20));
        assert_eq!(c.work.quiet(t0+Duration::from_secs(20)),Some(20));
        // 后台报告真实最近事件在 40 秒前：重放结束，按真实时刻计。
        c.quiet_since(40_000,t0+Duration::from_secs(20));
        assert!(!c.replaying);
        assert_eq!(c.work.quiet(t0+Duration::from_secs(20)),Some(40));
        // 之后的新事件照常算进度；非进度事件不重置。
        c.heard(false,t0+Duration::from_secs(21));
        assert_eq!(c.work.quiet(t0+Duration::from_secs(21)),Some(41));
        c.heard(true,t0+Duration::from_secs(22));
        assert!(c.work.quiet(t0+Duration::from_secs(22)).is_none());
    });
}

/// 已连接窗口断线重连、后台从头重放时同样开启重放保护；新后台报绝对时刻，跨批排队的耗时不被抹掉。
#[test]
fn every_reconnect_replays_safely_and_absolute_quiet_keeps_queued_time() {
    use std::time::{Instant,SystemTime,UNIX_EPOCH};
    let (_window,left,_right)=setup();
    left.inspect(|a|{
        let c=&mut a.chat;
        let t0=Instant::now();
        c.work.begin(t0);
        c.heard(true,t0+Duration::from_secs(1));
        assert!(c.work.quiet(t0+Duration::from_secs(1)).is_none());
        // 重连：游标之后重放的旧事件不算新进度。
        c.replay_again();
        c.heard(true,t0+Duration::from_secs(30));
        assert_eq!(c.work.quiet(t0+Duration::from_secs(30)),Some(29),"重放的旧事件不能把静默清零");
        // 新后台报最近真实事件的 Unix 毫秒：按本机时钟换算，消费前排队的时间也算进静默。
        let stamp=(SystemTime::now()-Duration::from_secs(50)).duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        assert!(stamp>crate::wire::QUIET_ABSOLUTE);
        let now=Instant::now();
        c.quiet_since(stamp,now);
        assert!(!c.replaying);
        let quiet=c.work.quiet(now).unwrap();
        assert!((49..=51).contains(&quiet),"{quiet}");
    });
    // 标记只在工作台内部用，编码往返不丢。
    let frame=crate::wire::Wire::encode(&crate::wire::Data::Replay);
    assert!(matches!(<crate::wire::Data as crate::wire::Wire>::decode(&frame),Some(crate::wire::Data::Replay)));
}

// 协作菜单「分工分析」等入口与主输入框走同一首轮确认；读不到准确默认值时不发送、打开模型面板。
#[test]
fn collaboration_first_send_goes_through_the_same_model_confirmation() {
    let (_window,left,right)=setup();
    let (owner,_events,first)=Client::local_queue();
    let (worker,_replies,second)=Client::local_queue();
    right.inspect(|a|{ a.chat.client=Some(owner); a.chat.meter.defaults=Default::default(); });
    let peer=left.inspect(|a|{ a.chat.client=Some(worker); Address::at(a,&a.chat) });
    assert!(menu::begin(start(right,left),Worker::Existing(peer),false).is_err());
    right.inspect(|a|{
        assert!(a.chat.meter.open(),"未确认模型时应打开模型面板");
        assert!(a.info.contains("模型"),"{}",a.info);
        assert!(a.chat.relay.job.is_none());
    });
    assert!(first().is_none() && second().is_none());
    // 选定模型与档位后同一入口正常发出，发出的就是面板显示的设置。
    right.inspect(|a|{ a.chat.meter.defaults.model="gpt-test".into(); a.chat.meter.defaults.effort="high".into(); a.chat.meter.loading=false; a.chat.meter.close(); });
    let _job=menu::begin(start(right,left),Worker::Existing(peer),false).unwrap();
    assert!(first().is_some_and(|sent|sent.contains("只核对代号")));
}

// 只有协作自动新建的专用成员首发时读不到准确默认值才不阻塞，沿用服务端默认并在卡片上注明。
#[test]
fn background_members_without_exact_defaults_run_and_are_marked_server_default() {
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(owner));
    let job=menu::begin(start(right,left),Worker::New("Codex"),false).unwrap();
    assert!(first().is_some());
    done(right,&events,"请核对");
    let (worker,_replies,second)=Client::local_queue();
    left.inspect(|a|{
        let c=&mut a.sessions.others[0];
        assert!(c.relay.dedicated,"自动新建的成员页");
        c.client=Some(worker);
        c.meter.defaults=Default::default();
    });
    tick(right.hwnd);
    assert!(second().is_some(),"自动新建的成员不因缺少默认值被拦下");
    let j=job.borrow();
    assert!(j.default_note(1).contains("服务端默认"));
    assert_eq!(j.default_note(0),"");
}

// 「发给对方并回传」「多方讨论」由发起会话先发第一条，同样核对发起会话的首发配置；
// 用户指派的已有成员即使不在前台也核对；确认不了一律不发、输入原样保留，已有成员不算「服务端默认」。
#[test]
fn direct_collaboration_checks_the_starting_chat_and_assigned_chats_in_background_tabs() {
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    let (worker,_replies,_second)=Client::local_queue();
    right.inspect(|a|{ a.chat.client=Some(owner); a.chat.meter.defaults=Default::default(); });
    let peer=left.inspect(|a|{ a.chat.explicit=true; a.chat.client=Some(worker); Address::at(a,&a.chat) });
    // 发给对方并回传：发起会话没确认模型 → 不发起，打开模型面板，草稿不动。
    assert!(menu::launch(start(right,left),Worker::Existing(peer),false,None,true).is_err());
    right.inspect(|a|{
        assert!(a.chat.meter.open() && a.info.contains("模型"),"{}",a.info);
        assert!(a.chat.relay.job.is_none() && a.draft.text()=="只核对代号");
        a.chat.meter.close();
    });
    // 多方讨论：同样先核对发起会话。
    for invite in [menu::Invite::Parallel,menu::Invite::Chain] {
        assert!(menu::launch(start(right,left),Worker::Invite(invite),false,None,true).is_err());
        right.inspect(|a|{ assert!(a.chat.relay.job.is_none()); a.chat.meter.close(); });
    }
    left.inspect(|a|assert!(a.sessions.others.iter().all(|c|!c.relay.dedicated),"被拦下时不留下新建的参与者"));
    assert!(first().is_none(),"发起会话一条都没发");
    // 发起会话确认后，指派一个切到后台的已打开页，它也没确认 → 不发，说明是哪一页要先选定。
    right.inspect(|a|{ a.chat.meter.defaults.model="gpt-test".into(); a.chat.meter.defaults.effort="high".into(); a.chat.meter.loading=false; });
    let (back,_back_replies,third)=Client::local_queue();
    let hidden=left.inspect(|a|{
        a.chat.explicit=true;
        a.chat.client=Some(back);
        a.chat.meter.defaults=Default::default();
        let addr=Address::at(a,&a.chat);
        assert!(a.create_slot(),"切到另一个页签，原页进入后台");
        addr
    });
    let err=menu::launch(start(right,left),Worker::Existing(hidden),false,None,true).err().unwrap();
    assert!(err.contains("已打开会话尚未确认"),"{err}");
    left.inspect(|a|{
        let n=hidden.locate(a).unwrap();
        assert_ne!(n,a.sessions.active,"不替用户切页签");
        assert!(a.slot(n).status.contains("模型"),"{}",a.slot(n).status);
    });
    assert!(first().is_none() && third().is_none());
    // 后台那一页确认后照常发起；已有成员不标「服务端默认」。
    left.inspect(|a|{ let n=hidden.locate(a).unwrap(); let c=a.slot_mut(n); c.meter.defaults.model="gpt-test".into(); c.meter.defaults.effort="low".into(); c.meter.loading=false; });
    let job=menu::launch(start(right,left),Worker::Existing(hidden),false,None,true).unwrap();
    assert!(first().is_some());
    done(right,&events,"交给对方");
    tick(right.hwnd);
    assert!(third().is_some(),"后台已打开页收到任务");
    assert_eq!(job.borrow().default_note(1),"","用户指派的已有成员不算服务端默认");
}

// 单文件协作换成新的只读发起页，由它发第一条：带上原页底栏显示的模型与档位，并按新页重新核对。
#[test]
fn single_file_collaboration_starts_from_a_read_only_page_with_the_shown_settings() {
    let (_window,_,_)=setup();
    let dir=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&dir.0).unwrap();
    let path=dir.0.join("one.txt");
    std::fs::write(&path,"a\n").unwrap();
    activate(&dir.0).unwrap();
    let [left,right]=current().unwrap().panes;
    right.inspect(|a|{
        a.switch_permission(Permission::Full);
        a.chat.meter.defaults.model="gpt-shown".into();
        a.chat.meter.defaults.effort="high".into();
        a.chat.meter.loading=false;
    });
    let shown=right.inspect(|a|a.first_settings().unwrap());
    let job=menu::reserve(start(right,left),Worker::New("Codex"),true,Some(path.clone()),false).unwrap();
    right.inspect(|a|{
        assert_eq!(a.chat.access,Permission::Read,"实际发第一条的是新的只读发起页");
        assert_eq!(Address::at(a,&a.chat),job.borrow().people[0]);
        let s=a.first_settings().expect("新发起页的首发配置已确认");
        assert_eq!((s.model.as_str(),s.effort.as_str()),(shown.model.as_str(),shown.effort.as_str()),"与原页底栏显示一致");
    });
    drop(job);
}

// 原页这一轮的配置确认不了时，新的只读发起页同样确认不了，不发起。
#[test]
fn single_file_collaboration_refuses_when_the_new_starter_cannot_confirm_settings() {
    let (_window,_,_)=setup();
    let dir2=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&dir2.0).unwrap();
    let path2=dir2.0.join("two.txt");
    std::fs::write(&path2,"b\n").unwrap();
    activate(&dir2.0).unwrap();
    let [left,right]=current().unwrap().panes;
    left.inspect(|a|{
        a.switch_permission(Permission::Full);
        assert!(a.chat.claude.is_some(),"新工作树左栏默认是 Claude 会话");
        a.reader.begin("之前问过","Claude");
        a.chat.claude.as_mut().unwrap().settings=Default::default();
        a.chat.meter.defaults=Default::default();
        assert!(a.chat.access==Permission::Full && !a.first_turn() && a.send_settings().model.is_empty());
    });
    let err=menu::reserve(start(left,right),Worker::New("Codex"),true,Some(path2),false).err().unwrap();
    assert!(err.contains("模型"),"{err}");
    left.inspect(|a|assert_eq!(a.chat.access,Permission::Full,"没有换出空配置的发起页"));
}

// 从已归档会话发起协作，正常读取输入框；确认受理后才回到活跃列表，被拒收时仍在已归档里。
#[test]
fn starting_collaboration_from_an_archived_chat_restores_it_to_the_active_list() {
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    let (worker,_replies,_second)=Client::local_queue();
    right.inspect(|a|{ a.chat.client=Some(owner); a.chat.marks.archived=true; a.chat.activity.set(1); });
    let peer=left.inspect(|a|{ a.chat.client=Some(worker); Address::at(a,&a.chat) });
    let _job=menu::begin(start(right,left),Worker::Existing(peer),false).unwrap();
    assert!(first().is_some_and(|sent|sent.contains("原任务\n只核对代号")),"应正常读取输入框内容");
    right.inspect(|a|assert!(a.chat.marks.archived && a.chat.unarchive_pending,"发出但还没受理时不提前解除归档"));
    running(right,&events);
    right.inspect(|a|{
        assert!(!a.chat.marks.archived,"后台确认受理后回到活跃列表");
        assert!(a.chat.activity.get()>1,"最近活动时间应刷新");
    });
}

// 已归档会话发消息被拒收时仍在已归档里。
#[test]
fn an_archived_chat_whose_message_is_refused_stays_archived() {
    let (_window,_left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    right.inspect(|a|{
        a.chat.client=Some(owner);
        a.chat.marks.archived=true;
        a.draft.replace("被拒收的消息");
        let hwnd=a.hwnd;
        a.submit(hwnd);
        assert!(a.chat.busy && a.chat.marks.archived);
    });
    assert!(first().is_some());
    events.send(Event::Failed("拒收".into())).unwrap();
    right.inspect(|a|{
        a.poll(a.hwnd);
        assert!(!a.chat.busy && a.chat.marks.archived && !a.chat.unarchive_pending,"被拒收不解除归档");
    });
    // 之后真正受理的一轮才解除。
    right.inspect(|a|{ a.draft.replace("再发一次"); let hwnd=a.hwnd; a.submit(hwnd); });
    assert!(first().is_some());
    running(right,&events);
    right.inspect(|a|assert!(!a.chat.marks.archived));
}

fn ask(source:Pane,target:Pane,text:&str)->Start {
    source.inspect(|a|{
        a.draft.replace(text);
        Start { scope:crate::guard::Scope::stamp(&a.directory),source:Address::at(a,&a.chat),target:target.hwnd,draft:Rc::new(a.draft.text()),expanded:None,epoch:POWER_EPOCH.get() }
    })
}

// 用户选中已有只读成员、任务里写了「复核」等词，需要换成没有上下文的新页时，新页沿用所选成员的只读权限
// 和它底栏显示的模型与档位，绝不换成完整权限、也不改走服务端默认。多方讨论选中的两位同样如此。
#[test]
fn review_tasks_keep_the_chosen_members_permission_and_settings_when_a_fresh_page_takes_over() {
    let (_window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(owner));
    let chosen=left.inspect(|a|{
        a.chat.access=Permission::Read;
        a.chat.meter.next=Some(crate::codex::usage::Settings { model:"gpt-chosen".into(),effort:"low".into() });
        a.chat.explicit=true;
        Address::at(a,&a.chat)
    });
    let shown=left.inspect(|a|{ let n=chosen.locate(a).unwrap(); a.slot_send_settings(n) });
    assert_eq!(shown.model,"gpt-chosen");
    let job=menu::launch(ask(right,left,"请独立复核这段结论"),Worker::Existing(chosen),false,None,true).unwrap();
    let member=job.borrow().people[1];
    assert_ne!(member.key,chosen.key,"独立复核换成没有上下文的新页");
    left.inspect(|a|{
        let c=a.slot(member.locate(a).unwrap());
        assert_eq!(c.access,Permission::Read,"新页沿用所选成员的只读权限，不放宽为完整权限");
        let next=c.meter.next.as_ref().expect("带上所选成员的模型与档位");
        assert_eq!((next.model.as_str(),next.effort.as_str()),("gpt-chosen","low"));
        assert_eq!(a.slot(chosen.locate(a).unwrap()).access,Permission::Read,"原会话不改");
        assert!(a.sessions.others.iter().chain([&a.chat]).all(|c|c.key==member.key || !c.relay.dedicated || c.access!=Permission::Full));
    });
    // 实际接单页首发时不算服务端默认。
    assert!(first().is_some());
    done(right,&events,"交给复核");
    let (worker,_replies,second)=Client::local_queue();
    left.inspect(|a|{ let n=member.locate(a).unwrap(); a.slot_mut(n).client=Some(worker); });
    tick(right.hwnd);
    assert!(second().is_some(),"新页收到任务");
    assert_eq!(job.borrow().default_note(1),"","带着已确认配置的接替页不算服务端默认");
}

#[test]
fn group_review_keeps_both_chosen_members_permissions() {
    let (_window,left,right)=setup();
    let (owner,_events,first)=Client::local_queue();
    right.inspect(|a|{ a.chat.access=Permission::Full; a.chat.client=Some(owner); });
    let one=left.inspect(|a|{ a.chat.access=Permission::Read; a.chat.explicit=true; Address::at(a,&a.chat) });
    let two=left.inspect(|a|{
        assert!(a.create_slot());
        a.chat.access=Permission::Review;
        a.chat.explicit=true;
        Address::at(a,&a.chat)
    });
    let job=menu::launch(ask(right,left,"两位分别 review 一下"),Worker::Parallel(one,two),false,None,true).unwrap();
    assert!(first().is_some());
    let people=job.borrow().people.clone();
    left.inspect(|a|{
        for (addr,chosen,access) in [(people[1],one,Permission::Read),(people[2],two,Permission::Review)] {
            assert_ne!(addr.key,chosen.key);
            assert_eq!(a.slot(addr.locate(a).unwrap()).access,access,"多方讨论换页同样沿用各自的权限");
        }
    });
}

// 追问遇到独立任务需要换页时，同样沿用原答复者的权限与模型档位。
#[test]
fn independent_followups_keep_the_answerers_permission() {
    let (_window,left,right)=setup();
    let (first,first_events,origin)=Client::local_queue();
    let (second,second_events,peer)=Client::local_queue();
    let worker=left.inspect(|a|{
        a.chat.client=Some(second);
        a.chat.explicit=true;
        a.chat.access=Permission::Read;
        Address::at(a,&a.chat)
    });
    right.inspect(|a|a.chat.client=Some(first));
    let job=menu::launch(start(right,left),Worker::Existing(worker),false,None,true).unwrap();
    origin().unwrap();
    done(right,&first_events,"发起");
    tick(right.hwnd);
    peer().unwrap();
    done(left,&second_events,"答复");
    tick(right.hwnd);
    origin().unwrap();
    done(right,&first_events,"汇总");
    right.inspect(|a|a.chat.unread=false);
    let answerer=job.borrow().people[1];
    // 用户在原答复者底栏为下一轮选了模型与档位：换页接替时原样带过去。
    left.inspect(|a|{ let n=answerer.locate(a).unwrap(); a.slot_mut(n).meter.next=Some(crate::codex::usage::Settings { model:"gpt-answer".into(),effort:"high".into() }); });
    let before=left.inspect(|a|a.sessions.others.len());
    match menu::follow(ask(right,left,"请独立复核刚才的结论"),&job,answerer) {
        Ok(next)=>{
            let member=next.borrow().people[1];
            assert_ne!(member.key,answerer.key);
            left.inspect(|a|{
                let c=a.slot(member.locate(a).unwrap());
                assert_eq!(c.access,Permission::Read,"换页沿用原答复者的只读权限");
                assert_eq!(c.meter.chosen_for_test().map(|s|s.model.as_str()),Some("gpt-answer"),"带上原答复者的模型与档位");
            });
        }
        // 新页发不出去时如实失败，不留下任何新页。
        Err(_)=>left.inspect(|a|assert_eq!(a.sessions.others.len(),before)),
    }
}

// 追问交给原答复者时发起会话自己不发消息，等原答复者确认受理才移出归档；对方拒收时仍在已归档里。
#[test]
fn archived_followup_source_waits_for_the_answerer_to_accept() {
    for refuse in [true,false] {
        let (_window,left,right)=setup();
        let (first,first_events,origin)=Client::local_queue();
        let (second,second_events,peer)=Client::local_queue();
        let worker=left.inspect(|a|{ a.chat.client=Some(second); a.chat.explicit=true; Address::at(a,&a.chat) });
        right.inspect(|a|a.chat.client=Some(first));
        let job=menu::launch(start(right,left),Worker::Existing(worker),false,None,true).unwrap();
        origin().unwrap();
        done(right,&first_events,"发起");
        tick(right.hwnd);
        peer().unwrap();
        done(left,&second_events,"答复");
        tick(right.hwnd);
        origin().unwrap();
        done(right,&first_events,"汇总");
        right.inspect(|a|{ a.chat.unread=false; a.chat.marks.archived=true; });
        let answerer=job.borrow().people[1];
        let _next=menu::follow(ask(right,left,"再确认这个数字"),&job,answerer).unwrap();
        assert!(peer().is_some(),"追问已交给原答复者");
        right.inspect(|a|{ release_archived(a); assert!(a.chat.marks.archived,"交出追问还不算受理"); });
        if refuse {
            second_events.send(Event::Failed("拒收".into())).unwrap();
            left.inspect(|a|a.poll(a.hwnd));
            right.inspect(|a|{ release_archived(a); assert!(a.chat.marks.archived,"原答复者拒收，发起会话仍在已归档里"); });
        } else {
            running(left,&second_events);
            right.inspect(|a|{ release_archived(a); assert!(!a.chat.marks.archived,"原答复者确认受理后回到活跃列表"); });
        }
    }
}

// 单文件协作换出新的只读发起页时，原页等新发起页的第一步确认受理才回到活跃列表。
#[test]
fn single_file_collaboration_unarchives_the_original_page_only_after_the_new_starter_is_accepted() {
    for refuse in [true,false] {
        let (_window,_,_)=setup();
        let dir=crate::config::TempDir(crate::config::temp_path());
        std::fs::create_dir_all(&dir.0).unwrap();
        let path=dir.0.join("one.txt");
        std::fs::write(&path,"a\n").unwrap();
        activate(&dir.0).unwrap();
        let [left,right]=current().unwrap().panes;
        right.inspect(|a|{
            // 原页为完整权限的 Codex 会话。
            assert!(a.create_slot());
            a.full_thread();
            assert!(a.chat.claude.is_none() && a.chat.gemini.is_none() && a.chat.access==Permission::Full);
            a.chat.explicit=true;
            a.chat.meter.defaults.model="gpt-shown".into();
            a.chat.meter.defaults.effort="high".into();
            a.chat.meter.loading=false;
            a.chat.marks.archived=true;
        });
        let original=right.inspect(|a|Address::at(a,&a.chat));
        let (starter,events,first)=Client::local_queue();
        let job=match menu::reserve(start(right,left),Worker::New("Codex"),true,Some(path.clone()),false) { Ok(j)=>j, Err(e)=>panic!("{e}") };
        right.inspect(|a|a.chat.client=Some(starter));
        // 第一步由新的只读发起页发出。
        let addr=job.borrow().current();
        let turn=send_step(&job,addr).unwrap().unwrap();
        job.borrow_mut().sent(turn);
        assert!((0..8).find_map(|_|first()).is_some(),"新的只读发起页发出第一步");
        menu::unarchive_for_test(&job,original);
        let archived=|pane:Pane|pane.inspect(|a|{ release_archived(a); let n=original.locate(a).unwrap(); a.slot(n).marks.archived });
        assert!(archived(right),"第一步只进了队列，原页仍在已归档里");
        if refuse {
            events.send(Event::Failed("拒收".into())).unwrap();
            right.inspect(|a|a.poll(a.hwnd));
            assert!(archived(right),"后台拒收，原页仍在已归档里");
        } else {
            running(right,&events);
            assert!(!archived(right),"新发起页确认受理后原页回到活跃列表");
        }
    }
}
