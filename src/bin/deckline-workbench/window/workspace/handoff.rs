//! 冻结用户选中的内容或完整回复。菜单只保留来源和目标的身份，落入草稿前再次核对。
use super::*;
use crate::language::tr;

pub(in crate::window) fn conversation(a:&App)->bool {
    a.chat.active && !a.cli_visible() && !a.chat.menu && !a.chat.loading && !a.chat.meter.open() && !a.chat.tasks.open() && !a.files.open()
}

struct Source {
    hwnd:HWND,
    side:usize,
    key:u64,
    turn:u64,
    agent:&'static str,
    selected:bool,
    text:String,
}

#[derive(Clone,Copy)]
enum Recipient {
    Existing(u64,u64),
    Codex,
    Claude,
    Temporary,
    Gemini,
}

/// 交接时要对方做什么：菜单里的名字，和写进草稿的那句话。最后一项只复制原文。
fn goals()->[(&'static str,&'static str);5] {
    [
        (tr("梳理需求","Sort out the requirements"),tr("请梳理下面的需求、约束和需要我确认的问题。","Go through the requirements below. List the constraints and the questions you need me to answer.")),
        (tr("制定实现步骤","Plan the steps"),tr("请根据下面的内容，梳理实现步骤和验证办法。","Based on the content below, work out the implementation steps and how to verify them.")),
        (tr("审查改动与风险","Review changes and risks"),tr("请复核下面的内容，指出遗漏和需要确认的问题。","Review the content below. Point out what is missing and which questions need an answer.")),
        (tr("核对审查意见","Check review comments"),tr("请根据项目逐条核对下面的审查意见，说明哪些需要修改以及如何验证。","Check each review comment below against the project. Say which ones need a change and how to verify it.")),
        (tr("仅复制原文","Copy the text only"),""),
    ]
}

pub(super) struct Delivery {
    source:Rc<Source>,
    recipient:Recipient,
    goal:(&'static str,&'static str),
}

pub(super) struct OptionRow {
    pub title:String,
    pub actions:Vec<(&'static str,Delivery)>,
}

fn extract(a:&mut App)->std::result::Result<Rc<Source>,&'static str> {
    if a.cli_visible() { return Err(tr("请先从 CLI 切回聊天再交接","Switch from the CLI back to the chat before handing off")) }
    if !conversation(a) { return Err(tr("请返回对话再交接","Go back to the chat before handing off")) }
    let selected=a.reader.has_selection();
    let text=if selected { a.reader.selected_up_to(chat::MAX_HANDOFF).ok_or(tr("所选内容超过 64 KB，请分段复制","The selection is over 64 KB. Copy it in parts"))? }
        else if a.chat.complete {
            let reply=a.chat.last_reply.as_ref().ok_or(tr("没有可交接的回复，请选中文字","No reply to hand off. Select some text"))?;
            if reply.len()>chat::MAX_HANDOFF { return Err(tr("回复超过 64 KB，请选中部分原文再复制","The reply is over 64 KB. Select part of it and copy that")) }
            reply.clone()
        }
        else { return Err(tr("请选中文字，或等本轮回复完成再交接","Select some text, or wait for this reply to finish")) };
    if text.trim().is_empty() { return Err(tr("没有可交接的文字，请重新选择","No text to hand off. Select again")) }
    if text.contains('\0') { return Err(tr("内容中含有无效字符，请重新选择正文","The text contains invalid characters. Select again")) }
    if attachments::pasted(&text) { return Err(tr("交接里含粘贴摘要，请只选正文，或重新粘贴原文","The selection contains a paste marker. Select only the text, or paste the original again")) }
    Ok(Rc::new(Source { hwnd:a.hwnd,side:a.side,key:a.chat.key,turn:a.chat.turn,agent:a.chat.agent(),selected,text }))
}

fn unavailable(a:&App,c:&chat::Chat)->Option<&'static str> {
    if c.relay.live() { Some(tr("接力中","In a relay")) }
    else if c.disconnected { Some(tr("已断开","Disconnected")) }
    else if c.busy || c.queued() || c.loading || c.terminal.as_ref().is_some_and(|t|t.in_use()) { Some(tr("正在运行","Running")) }
    else if a.slot_draft(c) || c.has_spare() { Some(tr("有草稿或附件","Has a draft or attachments")) }
    else { None }
}

fn place(a:&mut App,source:&Source,(label,goal):(&str,&str))->std::result::Result<(),&'static str> {
    if a.cli_visible() { return Err(tr("另一栏正开着 CLI，请先切回聊天","The other column is showing a CLI. Switch it back to the chat first")) }
    if !conversation(a) { return Err(tr("请让另一栏先返回对话","Bring the other column back to its chat first")) }
    if a.chat.relay.live() { return Err(tr("另一栏正在接力，请选择其他会话","The other column is in a relay. Choose another chat")) }
    if a.chat.disconnected { return Err(tr("另一栏已断开，请先新建或恢复会话","The other column is disconnected. Start or resume a chat first")) }
    if a.chat.busy || a.chat.queued() { return Err(tr("另一栏正在运行，完成后再交接","The other column is running. Hand off when it finishes")) }
    if a.slot_draft(&a.chat) || a.chat.has_spare() {
        return Err(tr("另一栏有草稿或附件，已保留原内容","The other column has a draft or attachments. They were kept"))
    }
    a.draft.insert(&source.draft(goal));
    a.chat.draft_origin=Some(chat::DraftOrigin {
        title:format!("{} {} · {label}",tr("来自","From"),source.agent),
        excerpt:crate::reader::excerpt(&source.text),
    });
    a.sync_draft_badge();
    a.draft.select(0,0);
    unsafe { SendMessageW(a.draft.hwnd,0xb7,None,None); }
    a.info=crate::language::tr("已填入交接草稿，请核对后再发送","Handoff draft filled in · review before sending").into();
    a.show_header_info();
    a.motion.start(a.hwnd);
    Ok(())
}

fn destination(from:HWND,side:usize)->std::result::Result<Pane,&'static str> {
    let pair=panes::visible().ok_or(tr("对话窗口已关闭","The chat window was closed"))?;
    if pair[side].hwnd!=from { return Err(tr("来源已切换，请重新选择","The source changed. Choose again")) }
    Ok(pair[1-side])
}

fn finish(from:HWND,to:Pane,result:std::result::Result<(),&'static str>) {
    if let Err(e)=result { feedback(from,e); return }
    feedback(from,tr("已放入另一栏草稿，尚未发送","Added to the other column's draft. Not sent yet"));
    notify();
    // 只放一栏时换到收到草稿的那一栏，方便接着核对。
    if let Some((_,side))=owner(to.hwnd) { panes::show(side,true); }
    unsafe {
        screens::show_target(to.hwnd);
        let _=SetFocus(Some(to.draft));
        let _=InvalidateRect(Some(to.hwnd),None,false);
    }
}

impl Source {
    fn draft(&self,goal:&str)->String {
        if goal.is_empty() { return self.text.clone() }
        let content=if self.selected { tr("选中内容","Selection") } else { tr("最近回复","Latest reply") };
        format!("{goal}\r\n\r\n〔{} · {content}〕\r\n{}",self.agent,self.text)
    }
}

impl Delivery {
    fn insert(self,a:&mut App)->std::result::Result<(),&'static str> {
        if !conversation(a) || a.details.is_some() { return Err(tr("请让另一栏先返回对话，或等加载完成","Bring the other column back to its chat, or wait until it has loaded")) }
        let opened=match self.recipient {
            Recipient::Existing(key,turn)=>{
                let Some(slot)=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==key && a.slot(i).turn==turn)
                    else { return Err(tr("目标会话已更换，请重新选择","The target chat changed. Choose again")) };
                if unavailable(a,a.slot(slot)).is_some() { return Err(tr("目标已开始任务或有了草稿，未交接","The target started a task or has a draft now. Not handed off")) }
                if slot!=a.sessions.active { a.select_slot(slot); }
                a.chat.key==key && a.chat.turn==turn
            }
            Recipient::Codex=>if a.create_slot() { a.full_thread(); true } else { false },
            Recipient::Claude=>a.create_project(Permission::Full),
            Recipient::Temporary=>a.new_claude(),
            Recipient::Gemini=>a.new_gemini(),
        };
        if !opened { return Err(tr("无法打开目标会话，未交接","Could not open the target chat. Not handed off")) }
        place(a,&self.source,self.goal)
    }

    pub(super) fn apply(self) {
        let s=&self.source;
        let from=s.hwnd;
        let to=match destination(from,s.side) { Ok(to)=>to,Err(e)=>return feedback(from,e) };
        if with_app(from,|a|conversation(a) && a.chat.key==s.key && a.chat.turn==s.turn)!=Some(true) {
            return feedback(from,tr("来源会话已变化，请重新选择","The source chat changed. Choose again"))
        }
        let result=with_app(to.hwnd,|a|self.insert(a)).unwrap_or(Err(tr("另一栏正在切换，请稍后重试","The other column is switching. Try again in a moment")));
        finish(from,to,result);
    }
}

fn options(source:Rc<Source>,a:&App)->Vec<OptionRow> {
    let mut rows=Vec::new();
    let mut add=|title:String,to:Option<Recipient>|{
        let actions=to.map(|recipient|goals().into_iter().map(|goal|{
            (goal.0,Delivery { source:source.clone(),recipient,goal })
        }).collect()).unwrap_or_default();
        rows.push(OptionRow { title,actions });
    };
    for i in 0..=a.sessions.others.len() {
        let c=a.slot(i);
        let blocked=unavailable(a,c);
        let title=if let Some(why)=blocked { format!("{} · {why}",c.agent()) }
            else { format!("{} {} · {}",c.agent(),c.mode(),a.slot_title(c).chars().take(28).collect::<String>()) };
        add(format!("{}#{} · {title}",if c.active { tr("当前 ","Current ") } else { "" },c.number),
            blocked.is_none().then_some(Recipient::Existing(c.key,c.turn)));
    }
    add(tr("＋ 新建 Codex · 完整权限","＋ New Codex · Full access").into(),Some(Recipient::Codex));
    add(tr("＋ 新建 Claude · 完整权限","＋ New Claude · Full access").into(),Some(Recipient::Claude));
    add(tr("＋ 新建 Claude 临时","＋ New temporary Claude").into(),Some(Recipient::Temporary));
    add(tr("＋ 新建 Gemini · 完整权限","＋ New Gemini · Full access").into(),Some(Recipient::Gemini));
    rows
}

pub(super) fn choose(from:HWND,side:usize) {
    let to=match destination(from,side) { Ok(to)=>to,Err(e)=>return feedback(from,e) };
    let source=match with_app(from,extract) {
        Some(Ok(source))=>source,
        Some(Err(e))=>return feedback(from,e),
        None=>return,
    };
    let caption=crate::language::tr("复制到另一栏草稿","Copy to other draft").to_string();
    let Some(rows)=with_app(to.hwnd,|a|options(source,a)) else { return };
    if sidebar::menu::handoff_menu(from,caption,rows).is_err() { feedback(from,tr("无法打开交接菜单，请重试","Could not open the handoff menu. Try again")); }
}

pub(in crate::window) fn transfer(from:HWND,side:usize) {
    let to=match destination(from,side) { Ok(to)=>to,Err(e)=>return feedback(from,e) };
    let goal=goals()[4];
    let result=with_app(from,extract).unwrap_or(Err(tr("请稍后重试","Try again in a moment"))).and_then(|source|{
        with_app(to.hwnd,|a|place(a,&source,goal)).unwrap_or(Err(tr("另一栏正在切换，请稍后重试","The other column is switching. Try again in a moment")))
    });
    finish(from,to,result);
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::TestWindow;

    fn setup()->(TestWindow,Pane,Pane) {
        let (frame,[left,right])=build().unwrap();
        let window=TestWindow(frame);
        sidebar::install(frame).unwrap();
        screens::resize().unwrap();
        right.inspect(|a|{
            assert!(a.new_claude());
            a.chat.complete=true;
            a.chat.last_reply=Some("交接正文".into());
        });
        (window,left,right)
    }

    fn choices(from:Pane,to:Pane)->Vec<OptionRow> {
        let source=from.inspect(extract).unwrap();
        to.inspect(|a|options(source,a))
    }

    #[test]
    fn draft_limit_counts_bytes_and_keeps_the_whole_answer() {
        let (_window,left,right)=setup();
        let exact="a".repeat(chat::MAX_HANDOFF);
        right.inspect(|a|{
            a.chat.last_reply=Some(exact.clone());
            assert_eq!(extract(a).unwrap().text,exact);
            a.chat.last_reply.as_mut().unwrap().push('字');
        });
        transfer(right.hwnd,1);
        left.inspect(|a|assert!(a.draft.text().is_empty()));
        right.inspect(|a|{
            assert!(a.header_info.as_ref().unwrap().1.contains("64 KB"));
            assert_eq!(a.chat.last_reply.as_ref().unwrap().len(),chat::MAX_HANDOFF+3);
        });
    }

    #[test]
    fn new_draft_preserves_original_and_never_starts_a_client() {
        let (_window,left,right)=setup();
        right.inspect(|a|a.chat.last_reply=Some("**交接正文**".into()));
        left.inspect(|a|a.draft.replace("留给我"));
        let mut rows=choices(right,left);
        assert!(rows[0].actions.is_empty());
        rows[1].actions.remove(1).1.apply();
        left.inspect(|a|{
            assert_eq!(a.sessions.active,1);
            assert_eq!(a.slot_title(&a.chat),"来自 Claude · 制定实现步骤");
            let [x,y,_]=a.starter(680.,800.).unwrap();
            assert!(a.example_at(680.,800.,x+20.,y+112.).is_none());
            assert_eq!(a.chat.draft_origin.as_ref().unwrap().excerpt,"交接正文");
            a.draw(a.hwnd).unwrap();
            assert!(a.draft.text().contains("**交接正文**"));
            assert!(!a.chat.busy && a.chat.client.is_none());
            a.select_slot(0);
            assert_eq!(a.draft.text(),"留给我");
            assert_eq!(a.slot_title(a.slot(1)),"来自 Claude · 制定实现步骤");
            a.select_slot(1);
            a.draft.clear();
            a.sync_draft_badge();
            assert!(a.chat.access==Permission::Full && a.chat.draft_origin.is_none() && !a.chat.busy);
            a.draft.replace("自己写的");
            assert_eq!(a.slot_title(&a.chat),"待发送草稿");
        });
    }

    #[test]
    fn raw_text_goes_only_to_the_chosen_session_and_respects_late_edits() {
        let (_window,left,right)=setup();
        left.inspect(|a|assert!(a.create_slot()));
        let mut rows=choices(right,left);
        left.inspect(|a|{ a.select_slot(0); a.draft.replace("稍后输入"); a.select_slot(1); });
        rows[0].actions.pop().unwrap().1.apply();
        left.inspect(|a|{
            assert_eq!(a.sessions.active,1);
            assert_eq!(a.slot(0).draft,"稍后输入");
            assert!(a.draft.text().is_empty());
            a.select_slot(0);
        });
        choices(right,left)[1].actions.pop().unwrap().1.apply();
        left.inspect(|a|{
            assert_eq!(a.sessions.active,1);
            assert_eq!(a.draft.text(),"交接正文");
            assert_eq!(a.slot(0).draft,"稍后输入");
            assert_eq!(activity(a),[0,0,0]);
        });
    }

    #[test]
    fn new_claude_targets_start_with_an_editable_draft_and_no_unread() {
        let (_window,left,right)=setup();
        for temporary in [false,true] {
            let mut rows=choices(right,left);
            let index=rows.iter().position(|r|r.title==if temporary { "＋ 新建 Claude 临时" } else { "＋ 新建 Claude · 完整权限" }).unwrap();
            rows[index].actions.remove(0).1.apply();
            left.inspect(|a|{
                assert_eq!(a.chat.temporary,temporary);
                assert_eq!(a.chat.project().is_some(),!temporary);
                assert!(a.chat.claude.is_some() && !a.chat.busy && a.chat.turn==0);
                assert_eq!(a.chat.access,if temporary { Permission::Read } else { Permission::Full });
                assert!(a.draft.text().contains("交接正文"));
                assert!(a.starter(680.,800.).is_some());
                assert_eq!(activity(a),[0,0,0]);
                a.draw(a.hwnd).unwrap();
            });
        }
    }

    #[test]
    fn gemini_handoff_stays_local_until_send_and_does_not_change_the_source() {
        let (_window,left,right)=setup();
        let mut rows=choices(right,left);
        let target=rows.iter_mut().find(|r|r.title.contains("Gemini")).unwrap();
        target.actions.remove(2).1.apply();
        left.inspect(|a|{
            assert_eq!(a.chat.agent(),"Gemini");
            assert!(a.chat.gemini.as_ref().unwrap().id().is_empty());
            assert_eq!(a.chat.access,Permission::Full);
            assert!(a.chat.client.is_none() && a.chat.claude.is_none() && !a.chat.busy);
            assert!(a.draft.text().contains("交接正文"));
            assert_eq!(activity(a),[0,0,0]);
            a.chat.menu=true;
            a.add_agent("Codex",sessions::Mode::Full);
            assert_eq!(a.chat.agent(),"Codex");
            assert_eq!(a.slot(1).agent(),"Gemini");
        });
        right.inspect(|a|assert!(a.chat.complete && !a.chat.busy));
    }

    #[test]
    fn repeated_enter_cannot_deliver_or_submit_a_second_time() {
        let (_window,left,right)=setup();
        choose(right.hwnd,1);
        let mut msg=MSG { hwnd:right.hwnd,message:WM_KEYDOWN,wParam:WPARAM(13),..Default::default() };
        assert!(sidebar::menu::input(&msg));
        msg.lParam=LPARAM(1<<30);
        assert!(!sidebar::menu::input(&msg));
        let once=left.inspect(|a|a.draft.text());
        assert!(once.contains("交接正文"));
        msg.hwnd=left.draft;
        msg.lParam=LPARAM(1<<30);
        let (client,_emit,receive)=crate::codex::Client::local_queue();
        left.inspect(|a|a.chat.client=Some(client));
        assert!(left.key(&mut msg,true,false));
        left.inspect(|a|assert!(a.draft.text()==once && !a.chat.busy));
        assert!(receive().is_none());
    }

    #[test]
    fn tool_preamble_is_not_part_of_the_last_codex_answer() {
        use crate::{codex::{Client,Event},history::operation::{Operation,State}};
        let (_window,left,right)=setup();
        left.inspect(|a|{
            let (client,emit,_receive)=Client::local_queue();
            a.chat.client=Some(client);
            a.chat.busy=true;
            a.chat.last_reply=Some(String::new());
            a.reader.begin("核对文件","Codex");
            emit.send(Event::Text("准备检查".into())).unwrap();
            emit.send(Event::Tool(Operation::local("read","Read","读取".into(),State::Running,"test",""))).unwrap();
            emit.send(Event::Tool(Operation::local("read","Read","读取".into(),State::Passed,"test","工具日志"))).unwrap();
            emit.send(Event::Text("检查完了".into())).unwrap();
            emit.send(Event::Done).unwrap();
            a.poll(a.hwnd);
            assert_eq!(a.chat.last_reply.as_deref(),Some("检查完了"));
        });
        transfer(left.hwnd,0);
        right.inspect(|a|{
            let draft=a.draft.text();
            assert!(draft.contains("检查完了") && !draft.contains("准备检查") && !draft.contains("工具日志"));
        });
    }

    #[test]
    fn stale_menu_cannot_follow_a_new_turn_or_another_worktree() {
        let (_window,left,right)=setup();
        let mut rows=choices(right,left);
        left.inspect(|a|a.chat.turn+=1);
        rows[0].actions.remove(0).1.apply();
        left.inspect(|a|assert!(a.draft.text().is_empty()));
        right.inspect(|a|a.chat.turn+=1);
        rows[2].actions.remove(0).1.apply();
        left.inspect(|a|assert!(a.sessions.others.is_empty()));
        let mut rows=choices(right,left);
        panes::open(&current().unwrap().dir.join("src"),Some(0)).unwrap();
        rows[1].actions.remove(0).1.apply();
        left.inspect(|a|assert!(a.sessions.others.is_empty() && a.draft.text().is_empty()));
        panes::visible().unwrap()[0].inspect(|a|assert!(a.sessions.others.len()==1 && a.draft.text().is_empty()));
    }
}
