//! 规则 11–13：协作期三态发送、接收对象与中断前确认的窗口回归。
use super::*;
use super::super::tests::TestWindow;
use crate::codex::{Client,Event};
use crate::window::steer::{Ctl,Mode,Plan};
use crate::json::Json;
use menu::{Start,Worker};

fn setup()->(TestWindow,Pane,Pane) {
    let (frame,[left,right])=build().unwrap();
    let window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    screens::resize().unwrap();
    (window,left,right)
}

fn start(source:Pane)->Start {
    source.inspect(|a|{
        a.draft.replace("只核对代号");
        Start { scope:crate::guard::Scope::stamp(&a.directory),source:Address::at(a,&a.chat),target:HWND::default(),draft:Rc::new(a.draft.text()),expanded:None,epoch:POWER_EPOCH.get() }
    })
}

fn done(pane:Pane,emit:&mpsc::Sender<Event>,text:&str) {
    for event in [Event::Running,Event::Text(text.into()),Event::Done] { emit.send(event).unwrap(); }
    pane.inspect(|a|a.poll(a.hwnd));
}

fn running(pane:Pane,emit:&mpsc::Sender<Event>) {
    emit.send(Event::Running).unwrap();
    pane.inspect(|a|a.poll(a.hwnd));
}

/// 右栏发起、左栏单人执行，执行人已接收并在运行。
fn single(no_steer:bool)->(TestWindow,Pane,Pane,Shared,mpsc::Sender<Event>,mpsc::Sender<Event>,impl Fn()->Option<String>,impl Fn()->Option<String>) {
    let (window,left,right)=setup();
    let (owner,events,first)=Client::local_queue();
    let (worker,replies,second)=Client::local_queue();
    right.inspect(|a|a.chat.client=Some(owner));
    let peer=left.inspect(|a|{ a.chat.client=Some(worker); a.chat.no_steer=no_steer; Address::at(a,&a.chat) });
    let mut s=start(right);
    s.target=left.hwnd;
    let job=menu::begin(s,Worker::Existing(peer),false).unwrap();
    assert!(first().is_some());
    done(right,&events,"请核对");
    tick(right.hwnd);
    assert!(second().is_some());
    running(left,&replies);
    (window,left,right,job,events,replies,first,second)
}

// 规则 11–12：协作中发起栏的输入框和主按钮可用；接收对象只列可达的，单人协作没有后续执行人。
#[test]
fn the_composer_stays_open_during_a_relay_and_lists_only_reachable_recipients() {
    let (_w,left,right,job,events,replies,first,_second)=single(false);
    right.inspect(|a|{
        assert!(a.chat.relay.live() && !a.chat.busy && a.compose_on());
        let (w,h)=(620.,760.);
        let layout=a.input_layout(w,h-FOOT-a.composer(h));
        assert!(layout.buttons().any(|(k,_)|k==crate::window::composer::Input::Main),"协作中保留主按钮");
        // 规则 12：对象按发送方式过滤：立即调整只能给当前执行人，稍后发送只能给发起人（汇总时）。
        a.set_mode(Mode::Steer);
        assert_eq!(a.targets(),vec![Target::Current]);
        a.set_mode(Mode::Later);
        assert_eq!(a.targets(),vec![Target::Owner]);
        a.set_mode(Mode::Steer);
        assert_eq!(a.target(),Target::Current);
        assert!(a.chat.relay.seat(a.chat.key,Target::Next).unwrap_err().contains("没有后续执行人"));
        // 三段方式加接收对象，共四个控件，互不重叠且都在状态条内。
        let status=h-FOOT-a.composer(h)-a.file_bar()-a.task_bar();
        let controls=a.send_controls(w,status);
        assert_eq!(controls.iter().map(|v|v.1).collect::<Vec<_>>(),vec![Ctl::Target,Ctl::Mode(Mode::Btw),Ctl::Mode(Mode::Later),Ctl::Mode(Mode::Steer)]);
        for pair in controls.windows(2) { assert!(pair[1].0[0]+pair[1].0[2]<=pair[0].0[0]); }
        assert!(controls.iter().all(|v|v.0[0]>0. && v.0[0]+v.0[2]<=w-6.),"{w} {controls:?}");
        a.cycle_target();
        assert_eq!(a.target(),Target::Current,"立即调整下只有当前执行人");
        // 用户选过发起人、又切到立即调整：原选对象失效，不自动改选，草稿保留并提示重选。
        a.chat.compose.target=Some(Target::Owner);
        assert!(matches!(a.plan(),Plan::Blocked(r) if r.contains("重新选择")));
        a.draft.replace("这句不能丢");
        a.send_compose();
        assert_eq!(a.draft.text(),"这句不能丢");
        assert_eq!(a.chat.compose.target,Some(Target::Owner),"不偷偷换人");
        let controls=a.send_controls(w,status);
        assert!(controls.iter().any(|v|v.1==Ctl::Target && (v.2.contains("需重选") || v.2.ends_with('?'))),"{controls:?}");
        a.cycle_target();
        assert_eq!(a.target(),Target::Current);
        a.draft.clear();
        // 极窄双栏：三种方式收成一个轮换按钮，接收对象入口仍在，控件都不越界。
        for narrow in [240.,300.] {
            let controls=a.send_controls(narrow,status);
            assert!(controls.iter().any(|v|v.1==Ctl::Target),"{narrow} {controls:?}");
            assert!(controls.iter().any(|v|matches!(v.1,Ctl::Mode(_))));
            assert!(controls.iter().all(|v|v.0[0]>=0. && v.0[0]+v.0[2]<=narrow),"{narrow} {controls:?}");
        }
    });
    done(left,&replies,"已核对");
    tick(right.hwnd);
    assert!(first().is_some());
    done(right,&events,"已汇总");
    assert!(job.borrow().state==State::Ended);
}

// 规则 11：协作中三种方式各自保留草稿（含附件状态），切换不丢输入；协作结束后其余草稿进暂存可取回。
#[test]
fn three_modes_keep_separate_drafts_through_a_relay_and_return_them_after() {
    let (_w,left,right,job,events,replies,first,_second)=single(false);
    right.inspect(|a|{
        a.set_mode(Mode::Steer);
        a.draft.replace("调整");
        a.set_mode(Mode::Later);
        assert_eq!(a.draft.text(),"");
        a.draft.replace("稍后");
        a.set_mode(Mode::Btw);
        assert_eq!(a.draft.text(),"");
        a.draft.replace("顺便");
        // 顺便问只在 BTW 抽屉里经只读通道发出，不发给任何协作会话。
        a.send_compose();
        assert!(a.draft.text().is_empty());
        assert_eq!(a.btw[&a.chat.key].exchanges[0].question,"顺便");
        // 再写一句不发，看它随模式保留。
        a.draft.replace("顺便");
        assert!(a.send_controls(a.size.0 as f32/a.scale,400.).iter().all(|v|v.1!=Ctl::Target),"顺便问不选接收对象");
        a.set_mode(Mode::Steer);
        assert_eq!(a.draft.text(),"调整");
        a.set_mode(Mode::Later);
        assert_eq!(a.draft.text(),"稍后");
        // 有暂存的模式草稿时，关页签按有草稿处理；顺便问草稿单独算，不算普通草稿。
        assert!(a.chat.manual_drafts().count()==1);
        assert_eq!(a.chat.btw_pending(),"顺便");
    });
    done(left,&replies,"已核对");
    tick(right.hwnd);
    let report=first().unwrap();
    assert!(!report.contains("调整") && !report.contains("顺便"),"其他模式的草稿不会被发出");
    done(right,&events,"已汇总");
    assert!(job.borrow().state==State::Ended);
    right.inspect(|a|{
        a.settle_compose();
        assert!(!a.compose_on());
        let spare=a.chat.spare.iter().map(|d|d.0.clone()).collect::<Vec<_>>();
        assert!(spare.contains(&"调整".to_string()) && !spare.contains(&"顺便".to_string()),"{spare:?}");
        assert_eq!(a.chat.btw_draft,"顺便","顺便问草稿保持 BTW 身份");
        assert_eq!(a.draft.text(),"稍后");
    });
}

// 规则 13：Codex 执行人运行中追加，不中断本轮；追加后的最终回复照常交接。
#[test]
fn a_codex_member_is_steered_without_interrupting_the_step() {
    let (_w,left,right,job,events,replies,first,_second)=single(false);
    right.inspect(|a|{
        a.set_mode(Mode::Steer);
        assert_eq!(a.plan(),Plan::Steer("Codex"));
        assert_eq!(a.plan_label(true),"运行中追加（不中断）");
        a.draft.replace("顺带核对第二项");
        a.send_compose();
        assert!(a.draft.text().is_empty() && a.info.contains("不中断"),"{}",a.info);
    });
    let turn=left.inspect(|a|{
        assert!(a.chat.steering() && a.chat.busy && !a.chat.stopping,"只追加，不停止");
        a.chat.turn
    });
    replies.send(Event::Steered(turn,true)).unwrap();
    left.inspect(|a|{ a.poll(a.hwnd); assert!(!a.chat.steering()); });
    done(left,&replies,"按追加核对完");
    tick(right.hwnd);
    assert!(first().unwrap().contains("按追加核对完"));
    assert!(job.borrow().log.iter().all(|l|!l.contains("中断")));
    done(right,&events,"已汇总");
    assert!(job.borrow().state==State::Ended && job.borrow().failure.is_none());
}

// 规则 13：不能运行中追加的执行人（Claude 旧后台、Gemini）先弹单行影响说明；确认后中断，改发调整给同一位，协作照常继续。
#[test]
fn an_interrupting_member_asks_first_then_resends_the_adjustment_and_the_relay_continues() {
    let (_w,left,right,job,events,replies,first,second)=single(true);
    right.inspect(|a|{
        a.set_mode(Mode::Steer);
        assert_eq!(a.plan(),Plan::Interrupt("Codex"));
        assert_eq!(a.plan_label(true),"中断并改发");
        a.draft.replace("改成只看第二项");
        a.send_compose();
        // 只出确认，不中断，草稿保留。
        assert!(a.chat.compose.confirm.is_some() && a.draft.text()=="改成只看第二项");
        let notice=a.interrupt_notice().unwrap();
        assert!(notice.contains("中止当前未完成的生成和工具调用") && notice.contains("改动会保留"),"{notice}");
        let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
        let status=h-FOOT-a.composer(h)-a.file_bar()-a.task_bar();
        let kinds=a.send_controls(w,status).into_iter().map(|v|v.1).collect::<Vec<_>>();
        assert_eq!(kinds,vec![Ctl::Dismiss,Ctl::Defer,Ctl::Confirm]);
        // Esc 只收起确认，不中断。
        a.dismiss_interrupt();
        assert!(a.chat.compose.confirm.is_none());
        a.send_compose();
    });
    left.inspect(|a|assert!(!a.chat.stopping && a.chat.busy));
    right.inspect(|a|a.click_send_control(Ctl::Confirm));
    left.inspect(|a|assert!(a.chat.stopping,"确认后才中断"));
    replies.send(Event::Stopped).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    assert!(job.borrow().state==State::Ready && job.borrow().failure.is_none(),"中断不按失败收尾");
    tick(right.hwnd);
    // 本地队列里先有一条停止指令。
    let resent=second().or_else(&second).unwrap_or_else(||panic!("{:?} {:?}",job.borrow().lines(),left.inspect(|a|(a.chat.busy,a.chat.stopping,a.chat.unread,a.chat.status.clone()))));
    assert!(resent.contains("〔用户调整方向〕") && resent.contains("改成只看第二项") && resent.contains("已产生的改动保留"),"{resent}");
    assert!(!resent.contains("只核对代号"),"不重发整份任务");
    left.inspect(|a|assert_eq!(a.reader.history.questions.last().map(|q|q.1.as_str()),Some("改成只看第二项")));
    running(left,&replies);
    done(left,&replies,"按调整核对完");
    tick(right.hwnd);
    assert!(first().unwrap().contains("按调整核对完"));
    done(right,&events,"已汇总");
    assert!(job.borrow().state==State::Ended && job.borrow().failure.is_none());
    right.inspect(|a|assert!(a.draft.text().is_empty()));
}

// 规则 13：确认条一键改选「稍后发送」：不打断执行人，同一段文字在本步完成后交给下一阶段（单人协作即汇总时交给发起人）。
#[test]
fn deferring_an_interrupt_attaches_the_text_to_the_next_stage_without_stopping() {
    let (_w,left,right,job,events,replies,first,_second)=single(true);
    right.inspect(|a|{
        a.set_mode(Mode::Later);
        a.draft.replace("另存的稍后草稿");
        a.set_mode(Mode::Steer);
        a.draft.replace("汇总时把风险单列");
        a.send_compose();
        a.click_send_control(Ctl::Defer);
        assert!(a.chat.compose.confirm.is_none() && a.draft.text().is_empty());
        assert_eq!(a.chat.send_mode(),Mode::Later);
        assert_eq!(a.chat.relay.notes(),1);
        assert!(a.chat.manual_drafts().any(|d|d.0=="另存的稍后草稿") && !a.chat.has_spare(),"原有稍后草稿不丢，也不占用暂存（否则汇总无法送回发起会话）");
        assert!(a.chat.relay.lines().iter().any(|l|l.contains("稍后发送") && l.contains("汇总时把风险单列")));
    });
    left.inspect(|a|assert!(!a.chat.stopping && a.chat.busy));
    done(left,&replies,"成员结果");
    tick(right.hwnd);
    let report=first().unwrap();
    assert!(report.contains("成员结果") && report.contains("〔用户补充 · 协作中追加〕\n汇总时把风险单列"),"{report}");
    right.inspect(|a|assert_eq!(a.chat.relay.notes(),0));
    done(right,&events,"已汇总");
    assert!(job.borrow().state==State::Ended);
    right.inspect(|a|{ a.settle_compose(); assert!(a.chat.spare.iter().any(|d|d.0=="另存的稍后草稿")); });
}

// 规则 12：链式协作中给后续执行人的补充，附在下一步任务里（不发给当前执行人）；当前执行人不能「稍后」。
#[test]
fn a_note_for_the_next_member_rides_on_the_following_task_only() {
    let (_window,left,right)=setup();
    let (first,first_events,origin)=Client::local_queue();
    let (second,second_events,peer)=Client::local_queue();
    let (third,third_events,last)=Client::local_queue();
    let worker=left.inspect(|a|{ a.chat.client=Some(second); a.chat.marks.name="执行".into(); Address::at(a,&a.chat) });
    let extra=right.inspect(|a|{
        a.chat.client=Some(third);
        a.chat.explicit=true;
        let target=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(first);
        target
    });
    let mut request=start(right);
    request.target=left.hwnd;
    let job=menu::launch(request,Worker::Chain(worker,extra),false,None,true).unwrap();
    assert!(origin().is_some());
    done(right,&first_events,"发起端正文");
    tick(right.hwnd);
    assert!(peer().unwrap().contains("发起端正文"));
    right.inspect(|a|{
        a.set_mode(Mode::Steer);
        assert_eq!(a.targets(),vec![Target::Current,Target::Next]);
        a.set_mode(Mode::Later);
        assert_eq!(a.targets(),vec![Target::Owner,Target::Next]);
        a.chat.compose.target=Some(Target::Current);
        a.draft.replace("给当前的");
        assert!(matches!(a.plan(),Plan::Blocked(_)));
        a.chat.compose.target=Some(Target::Next);
        assert_eq!(a.plan(),Plan::Later(Target::Next));
        a.draft.replace("复核时重点看边界");
        a.send_compose();
        assert!(a.draft.text().is_empty(),"{}",a.info);
        // 给后续执行人的「立即调整」同样附在下一步。
        a.set_mode(Mode::Steer);
        assert_eq!(a.plan(),Plan::Later(Target::Next));
    });
    done(left,&second_events,"第二条正文");
    tick(right.hwnd);
    let text=last().unwrap();
    assert!(text.contains("第二条正文") && text.contains("〔用户补充 · 协作中追加〕\n复核时重点看边界"),"{text}");
    done(right,&third_events,"第三条正文");
    tick(right.hwnd);
    let result=origin().unwrap();
    assert!(!result.contains("复核时重点看边界"),"补充只附一次");
    done(right,&first_events,"完成");
    tick(right.hwnd);
    assert!(job.borrow().state==State::Ended && peer().is_none());
}

// 协作中途结束时，还没交接的补充放回写下它的会话暂存，不静默丢弃。
#[test]
fn undelivered_notes_return_to_the_writer_when_the_relay_ends() {
    let (_w,_left,right,job,_events,_replies,_first,_second)=single(false);
    right.inspect(|a|{
        a.set_mode(Mode::Later);
        a.chat.compose.target=Some(Target::Owner);
        a.draft.replace("汇总时补一句");
        a.send_compose();
        assert_eq!(a.chat.relay.notes(),1);
        a.chat.relay.cancel();
        a.settle_compose();
        assert!(a.chat.spare.iter().any(|d|d.0=="汇总时补一句"));
    });
    assert!(job.borrow().state==State::Ended);
}

// 规则 13：确认中断后，只有对方确实停止（不是自然完成、失败或失联）才改发一次；改发换新的一次性投递凭据，
// 原凭据不复用；重复点击与再次推进都不会重发。
#[test]
fn only_a_confirmed_stop_resends_once_with_a_fresh_delivery_credential() {
    let (_w,left,right,job,events,replies,first,second)=single(true);
    right.inspect(|a|{
        a.set_mode(Mode::Steer);
        a.draft.replace("改成只看第二项");
        a.send_compose();
        a.click_send_control(Ctl::Confirm);
        // 重复点击确认不会再登记一次。
        a.draft.replace("改成只看第二项");
        a.click_send_control(Ctl::Confirm);
    });
    let key=left.inspect(|a|a.chat.key);
    job.borrow_mut().ordered=true;
    let before=left.inspect(|a|a.chat.relay.order_tag(a.chat.key)).unwrap();
    job.borrow_mut().ordered=false;
    replies.send(Event::Stopped).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    assert!(job.borrow().state==State::Ready && job.borrow().resend.is_some());
    job.borrow_mut().ordered=true;
    let after=left.inspect(|a|a.chat.relay.order_tag(a.chat.key)).unwrap();
    job.borrow_mut().ordered=false;
    assert!(after.starts_with(&before) && after!=before && after.ends_with("-1"),"{before} → {after}");
    assert!(after.len()<=80 && after.bytes().all(|b|b.is_ascii_hexdigit() || b==b'-'),"凭据格式仍可被 Host 接受");
    tick(right.hwnd);
    let resent=second().or_else(&second).unwrap();
    assert!(resent.contains("改成只看第二项"));
    tick(right.hwnd);
    tick(right.hwnd);
    assert!(second().is_none(),"不重发");
    // 只是进了本地队列：改发原文与写入者保留到对方确认接收。
    assert!(job.borrow().resend.is_some() && job.borrow().redirect.is_none(),"本地入队不算接收");
    running(left,&replies);
    assert!(job.borrow().resend.is_none(),"确认接收后才清掉改发原文");
    done(left,&replies,"按调整核对完");
    tick(right.hwnd);
    assert!(first().unwrap().contains("按调整核对完"));
    done(right,&events,"已汇总");
    let _=key;
}

// 规则 13/27：确认停止、改发已进本地队列后，Host 异步拒收（或失联）：改发原文完整退回写入者、不自动再投，
// 协作记录与发起会话状态带上具体拒收原因；迟到的旧轮回执不能清掉这次改发。
#[test]
fn a_resend_refused_by_the_host_after_queueing_returns_the_adjustment_with_the_real_reason() {
    let (_w,left,right,job,_events,replies,first,second)=single(true);
    right.inspect(|a|{
        a.set_mode(Mode::Steer);
        a.draft.replace("被拒收的调整");
        a.send_compose();
        a.click_send_control(Ctl::Confirm);
    });
    let old_turn=left.inspect(|a|a.chat.turn);
    replies.send(Event::Stopped).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    tick(right.hwnd);
    assert!(second().or_else(&second).is_some_and(|t|t.contains("被拒收的调整")));
    let (key,new_turn)=left.inspect(|a|(a.chat.key,a.chat.turn));
    assert_ne!(old_turn,new_turn);
    // 迟到的旧轮接收凭据：对不上这次改发，不清掉原文。
    job.borrow_mut().accept(key,old_turn);
    assert!(job.borrow().resend.is_some() && job.borrow().state==State::Sent,"旧回执不影响新尝试");
    // Host 在本地入队之后异步拒收。
    replies.send(Event::Failed("Host 拒收：已提交过这一步".into())).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    assert!(job.borrow().state==State::Ended && job.borrow().resend.is_none());
    assert!(job.borrow().log.iter().any(|l|l.contains("Host 拒收：已提交过这一步")),"协作记录带具体原因：{:?}",job.borrow().log);
    tick(right.hwnd);
    assert!(second().is_none() && first().is_none(),"不自动再投");
    right.inspect(|a|{
        assert!(a.chat.status.contains("Host 拒收"),"发起会话状态带具体原因：{}",a.chat.status);
        a.settle_compose();
        assert!(a.chat.spare.iter().any(|d|d.0=="被拒收的调整"),"改发原文退回写入者");
    });
}

// 规则 13：确认中断后对方却自然完成（或失败）：不改发，调整原文退回写下它的会话，本轮按原结局收尾（待用户核对）。
#[test]
fn a_natural_finish_or_failure_after_confirming_never_resends_and_returns_the_adjustment() {
    for failed in [false,true] {
        let (_w,left,right,job,events,replies,first,second)=single(true);
        right.inspect(|a|{
            a.set_mode(Mode::Steer);
            a.draft.replace("要退回的调整");
            a.send_compose();
            a.click_send_control(Ctl::Confirm);
        });
        if failed { replies.send(Event::Failed("网络错误".into())).unwrap(); left.inspect(|a|a.poll(a.hwnd)); }
        else { done(left,&replies,"自然完成的结果"); }
        assert!(job.borrow().resend.is_none() && job.borrow().redirect.is_none());
        // 自然完成：记录写明未改发；失败：协作按失败收尾，调整同样退回。
        if !failed { assert!(job.borrow().log.iter().any(|l|l.contains("自然完成") && l.contains("调整未改发")),"{:?}",job.borrow().log); }
        tick(right.hwnd);
        let _=second();
        assert!(second().is_none(),"没有改发");
        // 停止请求之后才到的完整回复按既有规则视为待核对，不自动交接，也不当作「已确认停止」去改发。
        assert!(first().is_none() && job.borrow().state==State::Ended);
        let _=&events;
        right.inspect(|a|{
            a.settle_compose();
            assert!(a.chat.spare.iter().any(|d|d.0=="要退回的调整"),"调整退回写下它的会话");
        });
    }
}

// 规则 13：改发正文超过 64 KB 时在中断前就拒绝，不先停对方，草稿保留。
#[test]
fn an_oversized_adjustment_is_refused_before_anything_is_stopped() {
    let (_w,left,right,job,_events,_replies,_first,_second)=single(true);
    let big="长".repeat(23*1024);
    right.inspect(|a|{
        a.set_mode(Mode::Steer);
        a.draft.replace(&big);
        a.send_compose();
        a.click_send_control(Ctl::Confirm);
        assert!(a.info.contains("64 KB"),"{}",a.info);
        assert_eq!(a.draft.text(),big);
    });
    left.inspect(|a|assert!(!a.chat.stopping && a.chat.busy));
    assert!(job.borrow().redirect.is_none());
}

// 规则 12：已进入汇总后不能再向发起人排入同一次汇总；随本步附上的补充直到对方确认接收前都按写入者保留，
// 协作在接收前结束时退回原处。
#[test]
fn owner_notes_stop_once_the_summary_starts_and_attached_notes_return_until_received() {
    let (_w,left,right,job,_events,replies,first,_second)=single(false);
    right.inspect(|a|{
        a.set_mode(Mode::Later);
        a.chat.compose.target=Some(Target::Owner);
        a.draft.replace("汇总时补一句");
        a.send_compose();
        assert_eq!(a.chat.relay.notes(),1);
    });
    done(left,&replies,"成员结果");
    tick(right.hwnd);
    assert!(first().unwrap().contains("汇总时补一句"));
    assert!(job.borrow().step==Step::Report && job.borrow().attached.len()==1,"附上后待接收，原文与写入者仍在");
    right.inspect(|a|{
        assert!(!a.targets().contains(&Target::Owner),"已进入汇总，不再列出发起人");
        assert!(a.chat.relay.queue_note(a.chat.key,Target::Owner,"迟到的补充".into(),None).is_err());
        a.chat.compose.target=Some(Target::Owner);
        a.draft.replace("迟到的补充");
        a.send_compose();
        assert_eq!(a.draft.text(),"迟到的补充","不排入、草稿保留");
        a.draft.clear();
        // 对方确认接收之前结束：附上的补充退回写下它的会话。
        a.chat.relay.cancel();
        a.settle_compose();
        assert!(a.chat.spare.iter().any(|d|d.0=="汇总时补一句"));
    });
}

// 规则 11–13：排队补充与待改发状态随后台保存，接回后完整还原（原文与写入者），不丢、不重发。
#[test]
fn parked_relays_keep_queued_notes_and_pending_resends_with_their_writers() {
    let (_w,left,right,job,_events,replies,_first,second)=single(true);
    right.inspect(|a|{
        a.set_mode(Mode::Later);
        a.chat.compose.target=Some(Target::Owner);
        a.draft.replace("汇总时补一句");
        a.send_compose();
        a.set_mode(Mode::Steer);
        a.chat.compose.target=Some(Target::Current);
        a.draft.replace("改发的调整");
        a.send_compose();
        a.click_send_control(Ctl::Confirm);
    });
    let owner=right.inspect(|a|a.chat.key);
    let state=park();
    assert!(state.contains("汇总时补一句") && state.contains("改发的调整"),"{state}");
    // 模拟接回：解开原任务，按保存的现场重新绑定。
    for p in [left,right] { p.inspect(|a|{ for i in 0..=a.sessions.others.len() { a.slot_mut(i).relay.job=None; } }); }
    resume_parked(&state);
    let job2=right.inspect(|a|a.chat.relay.job.clone()).expect("接回");
    assert!(!Rc::ptr_eq(&job,&job2));
    {
        let j=job2.borrow();
        assert_eq!(j.notes.len(),1);
        assert_eq!((j.notes[0].from,j.notes[0].text.as_str(),j.notes[0].to),(owner,"汇总时补一句",Target::Owner));
        assert!(j.redirect.as_ref().is_some_and(|r|r.2=="改发的调整" && r.3==owner));
    }
    // 接回后对方确认停止：只改发一次。
    replies.send(Event::Stopped).unwrap();
    left.inspect(|a|a.poll(a.hwnd));
    tick(right.hwnd);
    let resent=second().or_else(&second).unwrap();
    assert!(resent.contains("改发的调整"));
    tick(right.hwnd);
    assert!(second().is_none());
}

// 规则 12：选定接收对象时同时绑定具体会话与它将接收的任务步骤。换步后同一角色换了人（执行人交给复核人、
// 发起轮切到执行轮），不按角色改投，保留草稿提示重选。
#[test]
fn a_chosen_recipient_is_bound_to_its_session_and_step_and_never_rerouted() {
    let (_window,left,right)=setup();
    let (first,first_events,origin)=Client::local_queue();
    let (second,second_events,peer)=Client::local_queue();
    let (third,_third_events,last)=Client::local_queue();
    let worker=left.inspect(|a|{ a.chat.client=Some(second); a.chat.marks.name="执行".into(); Address::at(a,&a.chat) });
    let extra=right.inspect(|a|{
        a.chat.client=Some(third);
        a.chat.explicit=true;
        let target=Address::at(a,&a.chat);
        assert!(a.create_slot());
        a.chat.client=Some(first);
        target
    });
    let mut request=start(right);
    request.target=left.hwnd;
    let job=menu::launch(request,Worker::Chain(worker,extra),false,None,true).unwrap();
    assert!(origin().is_some());
    // 发起轮：选「后续执行人」= 执行人（执行这一步），先写好不发。
    right.inspect(|a|{
        a.set_mode(Mode::Later);
        for _ in 0..3 { if a.chat.compose.target==Some(Target::Next) { break } a.cycle_target(); }
        assert_eq!(a.chat.compose.target,Some(Target::Next));
        assert_eq!(a.chat.compose.bound,Some((worker.key,crate::relay_text::Step::Work)));
        a.draft.replace("只给执行人的补充");
    });
    // 发起轮结束、换到执行轮：「后续执行人」现在是复核人，原选对象失效。
    done(right,&first_events,"发起端正文");
    tick(right.hwnd);
    assert!(peer().is_some());
    right.inspect(|a|{
        assert!(a.target_choice().is_err_and(|e|e.contains("换人或换步")),"{:?}",a.target_choice());
        assert!(matches!(a.plan(),Plan::Blocked(_)));
        a.send_compose();
        assert_eq!(a.draft.text(),"只给执行人的补充","保留草稿");
        // 直接调用排入接口也按绑定核对，不改投复核人。
        assert!(a.chat.relay.queue_note(a.chat.key,Target::Next,"x".into(),Some((worker.key,crate::relay_text::Step::Work))).is_err());
    });
    assert!(job.borrow().notes.is_empty(),"没有排给复核人");
    // 执行轮：选「当前执行人」= 执行人这一步。执行人交给复核人后，「当前」已换人，不追加给复核人。
    right.inspect(|a|{
        a.set_mode(Mode::Steer);
        for _ in 0..3 { if a.chat.compose.target==Some(Target::Current) { break } a.cycle_target(); }
        assert_eq!(a.chat.compose.bound,Some((worker.key,crate::relay_text::Step::Work)));
    });
    done(left,&second_events,"第二条正文");
    tick(right.hwnd);
    let review=last().unwrap();
    assert!(!review.contains("只给执行人的补充"),"{review}");
    right.inspect(|a|{
        a.draft.replace("给执行人的调整");
        a.send_compose();
        assert_eq!(a.draft.text(),"给执行人的调整","换人后不发给复核人");
        assert!(a.info.contains("换人或换步"),"{}",a.info);
    });
    assert!(last().is_none(),"复核人没有收到任何追加");
}

// 规则 12/13：确认条的「改为稍后」写明交给谁；协作已结束时不盲目转成普通排队，草稿保留。
#[test]
fn the_later_button_names_its_recipient_and_never_falls_back_to_a_plain_queue() {
    let (_w,_left,right,job,_events,_replies,_first,second)=single(true);
    right.inspect(|a|{
        a.set_mode(Mode::Steer);
        a.draft.replace("要中断的调整");
        a.send_compose();
        let later=a.chat.compose.confirm.as_ref().and_then(|p|p.later.clone()).expect("有下次接收机会：汇总时的发起人");
        assert!(later.target==Target::Owner && !later.plain);
        let labels=a.send_controls(1000.,700.).into_iter().map(|c|c.2).collect::<Vec<_>>();
        assert!(labels.iter().any(|l|l.contains("汇总时交给发起人") && !l.contains("下一阶段")),"{labels:?}");
        let notice=a.interrupt_notice().unwrap();
        assert!(notice.contains("汇总时交给发起人") && !notice.contains("下一阶段"),"{notice}");
    });
    // 协作在点「改为稍后」之前结束：不转入普通排队，也不排给别人。
    right.inspect(|a|a.chat.relay.cancel());
    right.inspect(|a|{
        a.defer_interrupt();
        assert_eq!(a.draft.text(),"要中断的调整");
        assert!(!a.chat.queued() && a.info.contains("协作已结束"),"{}",a.info);
    });
    assert!(second().is_none() && job.borrow().notes.is_empty());
}

// 规则 12/13：接回失败时，旧补充与待改发的调整退回原写入者（不自动再投）；写入者找不到时不冒充发起人，
// 在发起会话留一份标明「待核对」的原文。
#[test]
fn a_failed_resume_returns_notes_and_adjustments_to_their_writers_without_faking_the_owner() {
    for gone in [false,true] {
        let (_w,left,right,_job,_events,_replies,_first,second)=single(true);
        right.inspect(|a|{
            a.set_mode(Mode::Later);
            a.chat.compose.target=Some(Target::Owner);
            a.draft.replace("汇总时补一句");
            a.send_compose();
            a.set_mode(Mode::Steer);
            a.chat.compose.target=Some(Target::Current);
            a.draft.replace("改发的调整");
            a.send_compose();
            a.click_send_control(Ctl::Confirm);
        });
        let (side,number)=right.inspect(|a|(a.side,a.chat.number));
        let mut state=park();
        if gone { state=state.replace(&format!("[{side},{number}]"),"[1,99]"); }
        for p in [left,right] { p.inspect(|a|{ for i in 0..=a.sessions.others.len() { a.slot_mut(i).relay.job=None; } }); }
        // 成员这一轮已变：接回失败。
        left.inspect(|a|a.chat.turn+=1);
        resume_parked(&state);
        assert!(right.inspect(|a|!a.chat.relay.live()));
        tick(right.hwnd);
        assert!(second().is_none(),"不自动再投");
        right.inspect(|a|{
            let spare=a.chat.spare.iter().map(|d|d.0.clone()).collect::<Vec<_>>();
            for text in ["汇总时补一句","改发的调整"] {
                assert!(spare.iter().any(|d|d.ends_with(text)),"{text} 退回：{spare:?}");
            }
            if gone { assert!(spare.iter().all(|d|d.contains("待核对") && d.contains("不是发起人所写")),"写入者不在时标明待核对：{spare:?}"); }
            else { assert!(spare.iter().all(|d|!d.contains("待核对"))); }
        });
    }
}

// 规则 12：手动协作不能从磁盘接回，但未送达的补充只存原文与写入者；重启后退回写入者，不重新派单。
#[test]
fn manual_relays_keep_held_notes_on_disk_and_return_them_after_a_restart() {
    let (_w,left,right,job,_events,_replies,first,second)=single(true);
    right.inspect(|a|{
        a.set_mode(Mode::Later);
        a.chat.compose.target=Some(Target::Owner);
        a.draft.replace("重启前的补充");
        a.send_compose();
    });
    assert!(!job.borrow().ordered);
    let saved=disk();
    let v=Json::parse(&saved).unwrap();
    let record=&v.arr()[0];
    assert!(record.get("held").bool() && record.get("members")==&Json::Null,"只存原文，不存可接回的成员：{saved}");
    assert!(saved.contains("重启前的补充"));
    for p in [left,right] { p.inspect(|a|{ for i in 0..=a.sessions.others.len() { a.slot_mut(i).relay.job=None; } }); }
    remember(&saved);
    resume_parked("[]");
    assert!(right.inspect(|a|a.chat.relay.job.is_none()),"不接回");
    tick(right.hwnd);
    assert!(first().is_none() && second().is_none(),"不重新派单");
    right.inspect(|a|assert!(a.chat.spare.iter().any(|d|d.0=="重启前的补充")));
}

/// 在主输入框按一次 Enter，经真实的按键分流与窗口过程处理。
fn press_enter(pane:Pane) {
    let mut msg=MSG { hwnd:pane.draft,message:WM_KEYDOWN,wParam:WPARAM(13),..Default::default() };
    assert!(pane.key(&mut msg,false,false));
}

/// 点输入框右侧的按钮。窄栏里覆盖式 BTW 抽屉会先吃掉一次外部点击，这里先收起它。
fn click_button(pane:Pane,want:crate::window::composer::Input) {
    pane.inspect(|a|a.close_drawer());
    pane.draw();
    let (x,y)=pane.inspect(|a|{
        let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
        let (_,[x,y,width,height])=a.input_layout(w,h-FOOT-a.composer(h)).buttons().find(|v|v.0==want).unwrap();
        (x+width/2.,y+height/2.)
    });
    pane.click(x as i32,y as i32);
}

/// 顺便问模式下写入 `/stop`：不弹指令菜单，按 Enter 与点主按钮都只作为 BTW 提问发出。
fn btw_stop_is_only_a_question(pane:Pane) {
    use crate::window::composer::Input;
    pane.inspect(|a|{ a.set_mode(Mode::Btw); a.draft.replace("/stop"); a.command_changed(); });
    pane.draw();
    pane.inspect(|a|assert!(!a.commands_visible() && !a.commands.open,"顺便问不弹本机指令"));
    let asked=|pane:Pane|pane.inspect(|a|a.btw.get(&a.chat.key).map_or(0,|b|b.exchanges.iter().filter(|e|e.question=="/stop").count()));
    // 本地没有真实 Claude 回答，发完一问后直接标为已答，好接着问下一句。
    let answered=|pane:Pane|pane.inspect(|a|{ let key=a.chat.key; if let Some(e)=a.btw.get_mut(&key).and_then(|b|b.exchanges.last_mut()) { e.state=crate::window::btw::State::Done; } });
    let before=asked(pane);
    press_enter(pane);
    pane.inspect(|a|assert!(!a.chat.stopping && a.draft.text().is_empty(),"Enter 只发顺便问"));
    assert_eq!(asked(pane),before+1);
    answered(pane);
    pane.inspect(|a|{ a.draft.replace("/stop"); a.command_changed(); assert!(!a.commands_visible()); });
    click_button(pane,Input::Main);
    pane.inspect(|a|assert!(!a.chat.stopping && a.draft.text().is_empty(),"主按钮只发顺便问"));
    assert_eq!(asked(pane),before+2);
    answered(pane);
    // 切换前已打开的旧菜单也不能在顺便问里确认。
    pane.inspect(|a|{
        a.draft.replace("/stop");
        a.commands=crate::window::commands::Menu::extras(a.chat.key,"/stop".into());
        assert!(!a.commands_visible());
        a.command_key(13);
        assert!(!a.chat.stopping && a.draft.text()=="/stop");
        a.draft.replace("");
    });
}

// 复审 #6：运行中切到顺便问，输入 `/stop` 不停主任务；独立停止按钮照常可用，回到主模式后 `/stop` 仍生效。
#[test]
fn btw_slash_stop_never_stops_a_running_chat_but_main_mode_still_does() {
    use crate::window::composer::Input;
    let (_w,left,_right)=setup();
    let (client,_emit,sent)=Client::local_queue();
    left.inspect(|a|{ a.chat.client=Some(client); a.chat.busy=true; a.chat.redirect=Some(false); });
    btw_stop_is_only_a_question(left);
    left.inspect(|a|assert!(a.chat.busy && a.chat.compose.btw));
    assert!(sent().is_none(),"顺便问不进入本会话");
    // 顺便问模式下，独立的停止按钮仍能停止主任务。
    click_button(left,Input::Stop);
    left.inspect(|a|{ assert!(a.chat.stopping); a.chat.stopping=false; });
    // 回到主模式，`/stop` 照常弹出并停止。
    left.inspect(|a|{
        a.set_mode(Mode::Later);
        a.draft.replace("/stop");
        a.command_changed();
        assert!(a.commands_visible());
    });
    press_enter(left);
    left.inspect(|a|assert!(a.chat.stopping && a.draft.text().is_empty()));
}

// 复审 #6：协作中执行人与发起人切到顺便问，`/stop` 不取消后续协作；执行人回到主模式后 `/stop` 仍停止并取消协作。
#[test]
fn btw_slash_stop_never_cancels_a_relay_but_main_mode_still_does() {
    let (_w,left,right,job,_events,_replies,_first,_second)=single(false);
    for pane in [left,right] {
        btw_stop_is_only_a_question(pane);
        assert!(job.borrow().state!=State::Ended && pane.inspect(|a|a.chat.relay.live()),"协作继续");
    }
    left.inspect(|a|assert!(a.chat.busy));
    left.inspect(|a|{
        a.set_mode(Mode::Steer);
        a.draft.replace("/stop");
        a.command_changed();
        assert!(a.commands_visible());
    });
    click_button(left,crate::window::composer::Input::Main);
    left.inspect(|a|assert!(a.chat.stopping && !a.chat.relay.live(),"主模式 /stop 停止本步并取消后续协作"));
}
