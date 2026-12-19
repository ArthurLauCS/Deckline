use super::*;

// 规则 11：普通单会话运行中同样是三种方式，各自保留草稿；排队与追加沿用原有处理，顺便问不发给本会话。
#[test]
fn a_running_chat_switches_modes_without_losing_drafts_and_btw_sends_nothing() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let (client,_emit,sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    a.chat.busy=true;
    a.chat.redirect=Some(false);
    assert!(!a.compose_on(),"普通运行中的排队与追加不走协作发送");
    a.draft.replace("排队的话");
    a.set_mode(Mode::Steer);
    assert!(a.chat.redirect() && a.draft.text().is_empty());
    a.draft.replace("追加的话");
    a.set_mode(Mode::Btw);
    assert!(a.compose_on() && a.draft.text().is_empty());
    assert_eq!(a.plan(),Plan::Btw);
    a.draft.replace("顺便问的话");
    a.send_compose();
    assert!(a.draft.text().is_empty(),"顺便问在 BTW 抽屉里发出");
    assert!(a.btw[&a.chat.key].exchanges[0].question=="顺便问的话");
    assert!(sent().is_none(),"顺便问不进入本会话");
    a.draft.replace("没发的顺便问");
    a.set_mode(Mode::Later);
    assert_eq!(a.draft.text(),"排队的话");
    assert!(!a.chat.redirect());
    // 普通排队照旧。
    a.toggle_queue();
    assert!(a.chat.queued() && a.draft.text().is_empty());
    // 运行结束后，其余主发送方式的草稿进暂存，可「换草稿」取回；没发的顺便问保持 BTW 身份，不进暂存。
    a.chat.busy=false;
    a.settle_compose();
    let spare=a.chat.spare.iter().map(|d|d.0.clone()).collect::<Vec<_>>();
    assert!(spare.contains(&"追加的话".to_string()) && !spare.iter().any(|s|s.contains("没发的顺便问")),"{spare:?}");
    assert_eq!(a.chat.btw_draft,"没发的顺便问");
    assert!(!a.chat.compose.btw);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

// 规则 13：确认中断前状态条只有确认、改选稍后与取消，宽窄两档都放得下，两档字号都不越界。
#[test]
fn interrupt_confirmation_fits_narrow_and_wide_panes() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.chat.busy=true;
    let seat=workspace::relay::Seat { key:1,turn:1,pane:hwnd,agent:"Gemini",label:"右栏 Gemini #2".into(),step:crate::relay_text::Step::Work };
    a.chat.compose.confirm=Some(Pending { target:Target::Current,seat,later:Some(Later { target:Target::Next,key:9,step:crate::relay_text::Step::Work,label:"左栏 Claude #3".into(),plain:false }) });
    for w in [446.,620.,1024.] {
        let controls=a.send_controls(w,300.);
        assert_eq!(controls.len(),3);
        let left=controls.iter().map(|v|v.0[0]).fold(f32::INFINITY,f32::min);
        assert!(left>=120.,"{w} {left}");
    }
    assert!(a.interrupt_notice().unwrap().contains("右栏 Gemini #2"));
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

// 规则 11、14–16：主输入框切到顺便问后没发的文字，任务结束、按 Enter（含审批/排队等主任务状态）、切换会话都不混进主草稿，
// 也不会发给主任务；只有在 BTW 里发出，或用户主动「带回主对话草稿 / 引用到草稿」才进入主草稿。
#[test]
fn unsent_btw_text_in_the_main_composer_never_becomes_a_main_message() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let (client,_emit,sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    a.chat.busy=true;
    a.chat.redirect=Some(true);
    a.draft.replace("主任务的调整");
    a.set_mode(Mode::Btw);
    a.draft.replace("还没发的顺便问");
    // 主任务排队或等审批时（三态控件关闭），Enter 仍只发往 BTW。
    a.chat.redirect=Some(false);
    a.set_mode(Mode::Later);
    a.draft.replace("排队的话");
    a.toggle_queue();
    assert!(a.chat.queued() && !a.compose_on());
    a.set_mode(Mode::Btw);
    assert_eq!(a.draft.text(),"还没发的顺便问");
    a.event(hwnd,SUBMIT,WPARAM(0),LPARAM(0));
    assert!(a.btw[&a.chat.key].exchanges.last().is_some_and(|e|e.question=="还没发的顺便问"),"Enter 只发 BTW");
    assert!(sent().is_none() && a.chat.queued(),"主任务与主排队都不动");
    // 再写一段不发，任务结束：文字移进 BTW 草稿，主输入框换回主草稿，Enter 也不会把它发给主对话。
    a.btw.get_mut(&a.chat.key).unwrap().exchanges.last_mut().unwrap().state=btw::State::Done;
    a.draft.replace("结束前没发的顺便问");
    a.close_drawer();
    a.toggle_queue();
    assert!(!a.chat.queued() && a.draft.text()=="结束前没发的顺便问","撤回的排队消息不放进顺便问输入框");
    a.chat.busy=false;
    a.settle_compose();
    assert!(!a.chat.compose.btw && !a.draft.text().contains("顺便问"),"{}",a.draft.text());
    assert!(a.chat.spare.iter().all(|d|!d.0.contains("顺便问")));
    assert_eq!(a.chat.btw_draft,"结束前没发的顺便问");
    // 打开 BTW：草稿进 BTW 输入框，只会发往 BTW。
    a.open_btw_panel(None,true);
    a.draw(hwnd).unwrap();
    assert_eq!(a.btw_edit.text(),"结束前没发的顺便问");
    assert!(a.chat.btw_draft.is_empty());
    // 切换会话：顺便问模式与文字跟着原会话，不会出现在另一个会话的主草稿里。
    a.close_drawer();
    a.chat.busy=true;
    a.set_mode(Mode::Btw);
    a.draft.replace("切换前的顺便问");
    let first=a.chat.key;
    assert!(a.create_slot());
    assert!(!a.draft.text().contains("顺便问") && !a.chat.compose.btw);
    a.select_slot(0);
    assert_eq!(a.chat.key,first);
    assert!(a.chat.compose.btw && a.draft.text()=="切换前的顺便问");
    assert!(sent().is_none());
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

// 规则 17：处于顺便问模式时（无论主会话在等成员还是已空闲），「换草稿」与退回的未发消息都不跨过 BTW 边界：
// BTW 文字不进主暂存，主暂存也不换进 BTW 输入框。
#[test]
fn swapping_drafts_in_btw_mode_never_mixes_btw_text_with_saved_main_drafts() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let (client,_emit,sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    a.chat.busy=true;
    a.chat.redirect=Some(false);
    a.set_mode(Mode::Btw);
    a.draft.replace("没发的顺便问");
    a.chat.spare.push_back(("主草稿暂存".into(),Default::default()));
    // 发起人这一轮已结束、仍在等成员（不忙、协作仍在）与普通空闲两种情况都一样。
    for _ in 0..2 {
        a.chat.busy=false;
        assert!(a.chat.compose.btw);
        assert!(!a.chat.can_swap(),"顺便问模式下不提供换草稿");
        a.swap_draft();
        assert_eq!(a.draft.text(),"没发的顺便问","BTW 文字留在 BTW 输入框");
        assert!(a.chat.spare.len()==1 && a.chat.spare[0].0=="主草稿暂存","主暂存不变，BTW 文字没混进去");
        assert!(a.info.contains("顺便问") || a.info.contains("BTW"));
        // 退回的未发主消息也只进暂存，不进 BTW 输入框。
        a.chat.unsent=Some(("退回的主消息".into(),Default::default()));
        a.restore_unsent();
        assert_eq!(a.draft.text(),"没发的顺便问");
        assert!(a.chat.spare.iter().any(|d|d.0=="退回的主消息") && a.chat.spare.iter().all(|d|!d.0.contains("顺便问")));
        a.chat.spare.retain(|d|d.0!="退回的主消息");
    }
    // 回到主发送方式后才能换草稿，换出来的是主草稿，且 BTW 文字已移进 BTW 草稿而不是暂存。
    a.chat.busy=true;
    a.set_mode(Mode::Later);
    a.chat.busy=false;
    assert!(!a.chat.compose.btw && a.chat.btw_draft.contains("没发的顺便问") || a.chat.compose.drafts[Mode::Btw.index()].0.contains("没发的顺便问"));
    a.swap_draft();
    assert!(a.chat.spare.iter().all(|d|!d.0.contains("顺便问")),"换草稿后暂存里没有 BTW 文字");
    assert!(sent().is_none());
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

// 规则 27：连到缺能力的旧 Host 时，新发、运行中追加、排队续发、确认中断都在动手前拦下（不先停旧任务再拒绝），
// 草稿保留并说明原因；旧任务的主动停止照常可用。
#[test]
fn an_old_host_refuses_new_turns_steers_and_interrupts_but_still_stops() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let (client,_emit,sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    chat::OLD_HOST.set(true);
    a.draft.replace("新消息");
    a.submit(hwnd);
    assert!(sent().is_none() && !a.chat.busy && a.draft.text()=="新消息");
    assert!(a.info.contains("旧版本"),"{}",a.info);
    // 运行中：追加、排队与「停止并改发」都不动手。
    a.chat.busy=true;
    a.chat.turn=3;
    a.chat.redirect=Some(true);
    a.info.clear();
    a.send_busy(false);
    assert!(!a.chat.steering() && !a.chat.stopping && a.info.contains("旧版本"));
    a.chat.redirect=Some(false);
    a.toggle_queue();
    assert!(!a.chat.queued() && a.draft.text()=="新消息");
    assert!(a.steer_now("调整".into(),true,a.chat.key).is_err_and(|e|e.contains("旧版本")));
    assert!(!a.chat.stopping,"确认中断前就拦下，不先停旧任务");
    a.set_mode(Mode::Btw);
    assert_eq!(a.plan(),Plan::Btw,"顺便问不经过后台");
    a.set_mode(Mode::Steer);
    a.chat.compose.btw=false;
    // 主动停止仍然可用。
    a.submit(hwnd);
    assert!(a.chat.stopping);
    chat::OLD_HOST.set(false);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

// 规则 27：断线重连、本次握手还没就绪时，不按上一次连接的能力行事：新发、追加、排队续发与确认中断都先拦下，
// 草稿保留、不先停旧任务；主动停止照常可用。
#[test]
fn before_the_reconnect_handshake_is_ready_nothing_is_steered_or_interrupted_but_stop_works() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let (client,_emit,sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    chat::RECONNECTING.set(true);
    a.chat.busy=true;
    a.chat.turn=3;
    a.chat.redirect=Some(true);
    a.draft.replace("调整方向");
    a.send_busy(false);
    assert!(!a.chat.steering() && !a.chat.stopping && a.info.contains("重新连接"),"{}",a.info);
    assert!(a.steer_now("调整".into(),true,a.chat.key).is_err_and(|e|e.contains("重新连接")));
    assert!(!a.chat.stopping,"握手未就绪：确认中断也不先停");
    assert_eq!(a.draft.text(),"调整方向","草稿保留");
    assert!(sent().is_none());
    // 主动停止不经过能力核对。
    a.chat.compose.btw=false;
    a.submit(hwnd);
    assert!(a.chat.stopping);
    chat::RECONNECTING.set(false);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

// 规则 13：普通单会话按目标真实能力处理：Claude 走原生运行中追加（不中断）；不能无中断注入的目标（Gemini，
// 或缺追加能力的旧后台下的 Claude）先在状态条给出完整影响说明，确认后才停止并改发，也可改为排队或取消。
#[test]
fn ordinary_chats_steer_claude_natively_and_ask_before_interrupting_others() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    // Claude：不中断追加。
    let (session,steered)=crate::claude::Session::local_steer();
    a.chat.claude=Some(session);
    a.chat.busy=true;
    a.chat.turn=5;
    a.chat.redirect=Some(true);
    assert!(a.chat.native_steer());
    a.draft.replace("顺带看下边界");
    a.event(hwnd,SUBMIT,WPARAM(0),LPARAM(0));
    assert_eq!(steered(),Some((5,"顺带看下边界".into())));
    assert!(!a.chat.stopping && a.chat.steering() && a.chat.compose.confirm.is_none(),"不停止、不弹中断确认");
    assert!(a.draft.text().is_empty());
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }

    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let (client,_emit,_sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    a.chat.no_steer=true;
    a.chat.busy=true;
    a.chat.turn=6;
    a.chat.redirect=Some(true);
    a.draft.replace("改成只看第二项");
    a.event(hwnd,SUBMIT,WPARAM(0),LPARAM(0));
    assert!(a.chat.compose.confirm.is_some() && !a.chat.stopping && a.draft.text()=="改成只看第二项","先确认，不中断");
    let notice=a.interrupt_notice().unwrap();
    assert!(notice.contains("中止当前未完成的生成和工具调用") && notice.contains("改动会保留") && notice.contains("排队"),"{notice}");
    let kinds=a.send_controls(620.,300.).into_iter().map(|v|v.1).collect::<Vec<_>>();
    assert_eq!(kinds,vec![Ctl::Dismiss,Ctl::Defer,Ctl::Confirm]);
    // 改为排队：不停止，草稿排到本轮之后。
    a.click_send_control(Ctl::Defer);
    assert!(a.chat.queued() && !a.chat.stopping && a.draft.text().is_empty());
    a.toggle_queue();
    assert_eq!(a.draft.text(),"改成只看第二项");
    // 确认中断：此时才停止，确认停止后发出这一条。
    a.chat.redirect=Some(true);
    a.event(hwnd,SUBMIT,WPARAM(0),LPARAM(0));
    a.click_send_control(Ctl::Confirm);
    assert!(a.chat.stopping && a.chat.queued() && a.chat.compose.confirm.is_none());
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

// 规则 13：窄双栏下中断影响说明按宽度完整换行（中英文、两档字号），不截断后果；
// 极窄时三种方式收成一个轮换按钮，接收对象入口仍在。
#[test]
fn interrupt_notice_wraps_completely_and_the_recipient_stays_reachable_when_narrow() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.chat.busy=true;
    let seat=workspace::relay::Seat { key:1,turn:1,pane:hwnd,agent:"Gemini",label:"右栏 Gemini #2".into(),step:crate::relay_text::Step::Work };
    a.chat.compose.confirm=Some(Pending { target:Target::Current,seat,later:Some(Later { target:Target::Next,key:9,step:crate::relay_text::Step::Work,label:"左栏 Claude #3".into(),plain:false }) });
    for en in [false,true] {
        crate::language::set(en);
        let notice=a.interrupt_notice().unwrap();
        for size in [crate::style::METRICS.project,16.] {
            for w in [300.,446.,620.] {
                let room=w-48.;
                let lines=App::wrap_notice(&notice,room,|s|mono_width(s,size));
                assert!(lines.len()>1 || mono_width(&notice,size)<=room);
                assert!(lines.iter().all(|l|mono_width(l,size)<=room+0.01),"{w} {size}");
                let joined=lines.concat();
                let squeeze=|s:&str|s.chars().filter(|c|*c!=' ').collect::<String>();
                assert_eq!(squeeze(&joined),squeeze(&notice),"换行不丢字");
                assert!(joined.contains(if en { "kept" } else { "改动会保留" }),"后果完整可见");
            }
        }
    }
    crate::language::set(false);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
