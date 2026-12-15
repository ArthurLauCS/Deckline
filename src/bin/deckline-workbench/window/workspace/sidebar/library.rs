//! 会话操作固定到原窗口和会话编号，筛选和重排不会改变操作目标。
use super::*;

#[derive(Clone,Copy)]
pub(super) enum Edit { Name, Pin(bool), Archive(bool), Sleep }

fn session<T>(target:Target,f:impl FnOnce(&mut chat::Chat)->T)->Option<T> {
    with_app(target.pane,|a| {
        std::iter::once(&mut a.chat).chain(&mut a.sessions.others).find(|c|c.key==target.session).map(f)
    }).flatten()
}

pub(super) fn options(target:Target,point:(f32,f32)) {
    let Some((marks,sleep))=session(target,|c|(c.marks.clone(),c.project().is_some_and(|p|p.resume) && !c.asleep() && !c.busy)) else {
        return error("会话已经关闭")
    };
    let mut rows=vec![("重命名",Edit::Name)];
    if !marks.archived {
        rows.push((if marks.pinned { "取消置顶" } else { "置顶会话" },Edit::Pin(!marks.pinned)));
    }
    rows.push((if marks.archived { "移出归档" } else { "归档会话" },Edit::Archive(!marks.archived)));
    if sleep { rows.push(("立即休眠",Edit::Sleep)); }
    if menu::session_menu(target,point,rows).is_err() { error("无法打开会话菜单"); }
}

pub(super) fn apply(target:Target,cmd:Edit) {
    if matches!(cmd,Edit::Name) {
        let Some(name)=with_app(target.pane,|a|(0..=a.sessions.others.len()).map(|i|a.slot(i))
            .find(|c|c.key==target.session).map(|c|a.slot_title(c).chars().take(48).collect::<String>())).flatten()
            else { return error("会话已经关闭") };
        if let Some((bar,edit))=access(|b|{
            b.editing=Some(target);
            b.feed.peek=None;
            b.chat_input.replace(&name);
            b.notice="清空恢复原名".into();
            (b.hwnd,b.chat_input.hwnd)
        }) { unsafe {
            redraw();
            let _=UpdateWindow(bar);
            let _=SetFocus(Some(edit));
            SendMessageW(edit,0xb1,Some(WPARAM(0)),Some(LPARAM(-1)));
        }}
        return
    }
    let message=session(target,|c|match cmd {
        Edit::Name=>"",
        Edit::Pin(value)=>{
            c.marks.pinned=value;
            if value { c.marks.archived=false; }
            if value { "会话已置顶" } else { "已取消置顶" }
        }
        Edit::Archive(value)=>{
            if value && (c.relay.live() || c.busy || c.queued() || c.loading || c.tasks.pending().is_some()) { return "任务尚未结束，稍后再归档" }
            c.marks.archived=value;
            if value { c.marks.pinned=false; }
            if value { "已归档" } else { "已放回会话列表" }
        }
        Edit::Sleep=>{
            if !c.sleep_if_idle() { return "会话状态已改变，暂时不能休眠" }
            "已休眠，发送时恢复"
        }
    }).unwrap_or("会话已经关闭");
    access(|b|{ b.feed.peek=None; b.feed.shown.clear(); b.feed.top=0; });
    error(message);
    refresh_panes();
    notify();
}

pub(super) fn finish(save:bool) {
    let Some((target,text,hwnd))=access(|b|{
        let target=b.editing.take()?;
        let text=b.chat_input.text();
        b.chat_input.replace(&b.feed.search);
        b.notice.clear();
        Some((target,text,b.hwnd))
    }).flatten() else { return };
    if save {
        let name=text.trim().chars().filter(|c|!c.is_control()).take(48).collect::<String>();
        if session(target,|c|c.marks.name=name).is_none() { error("会话已经关闭"); }
        restore::changed();
        refresh_panes();
    }
    unsafe { let _=SetFocus(Some(hwnd)); }
    redraw();
}

pub(super) fn key_down(msg:&MSG,ctrl:bool)->bool {
    if access(|b|b.chat_input.hwnd)!=Some(msg.hwnd) { return false }
    let editing=access(|b|b.editing.is_some())==Some(true);
    match msg.wParam.0 {
        13 if editing=>finish(true),
        27 if editing=>finish(false),
        27=>unsafe { let _=SetWindowTextW(msg.hwnd,w!("")); },
        13=>{
            if let Some(target)=access(|b|b.feed.shown.first().map(|r|r.target)).flatten() {
                run_action(Action::Visit(target));
            }
        }
        65 if ctrl=>unsafe { SendMessageW(msg.hwnd,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); },
        _=>return false,
    }
    true
}

impl Sidebar {
    pub(super) fn chat_options(&self,x:f32,y:f32)->Option<Action> {
        let start=self.list_left();
        if self.editing.is_some() || self.tab()!=Tab::Chats || y<self.tree_y() || x<start+10. || x>=start+self.feed_width()-10. { return None }
        let row=self.feed.shown.get(((y-self.tree_y())/SIZE.get().item) as usize)?;
        Some(Action::ChatOptions(row.target,(x,y)))
    }

    pub(super) fn input_position(&mut self,dpi:u32)->Result<()> {
        if self.expanded() && self.tab()==Tab::Chats && self.feed_width()>0. {
            let start=self.list_left();
            let width=if self.editing.is_some() { self.feed_width()-158. } else { self.feed_width()-255. };
            self.chat_input.place(dpi,start+52.,self.tree_y()-28.,width,21.)?;
        } else {
            if self.editing.take().is_some() {
                self.chat_input.replace(&self.feed.search);
                self.notice.clear();
            }
            self.chat_input.hide();
        }
        Ok(())
    }
}
