//! 会话操作固定到原窗口和会话编号，筛选和重排不会改变操作目标。
use super::*;
use crate::window::workspace::restore::catalog;

#[derive(Clone,Copy)]
pub(super) enum Edit { Name, Pin(bool), Archive(bool), Sleep, Delete }

fn session<T>(target:Target,f:impl FnOnce(&mut chat::Chat)->T)->Option<T> {
    with_app(target.pane,|a| {
        std::iter::once(&mut a.chat).chain(&mut a.sessions.others).find(|c|c.key==target.session).map(f)
    }).flatten()
}

/// 阶段 1 规则 5：已关闭、只在会话目录里的主会话。没有窗格，按目录里的列表身份找。
fn closed(target:Target)->Option<catalog::Entry> {
    if target.pane!=HWND::default() { return None }
    catalog::find(target.session)
}

/// 阶段 1 规则 2：临时会话与还没发过消息的空白页签不进长期会话列表，也就不能归档（归档后无处找回）。
pub(in crate::window) fn archivable(a:&App,c:&chat::Chat)->bool { !c.temporary && a.conversed(c) }

pub(super) fn options(target:Target,point:(f32,f32)) {
    let found=with_app(target.pane,|a|(0..=a.sessions.others.len()).map(|i|a.slot(i)).find(|c|c.key==target.session)
        .map(|c|(c.marks.clone(),c.project().is_some_and(|p|p.resume) && !c.asleep() && !c.busy,archivable(a,c)))).flatten()
        .or_else(||closed(target).map(|e|(e.marks,false,true)));
    let Some((marks,sleep,archive))=found else {
        return error(crate::language::tr("会话已经关闭","Chat closed"))
    };
    let mut rows=vec![(crate::language::tr("重命名","Rename"),Edit::Name)];
    if !marks.archived {
        rows.push((if marks.pinned { crate::language::tr("取消置顶","Unpin") } else { crate::language::tr("置顶会话","Pin chat") },Edit::Pin(!marks.pinned)));
    }
    if archive || marks.archived {
        rows.push((if marks.archived { crate::language::tr("移出归档","Unarchive") } else { crate::language::tr("归档会话","Archive chat") },Edit::Archive(!marks.archived)));
    }
    if sleep { rows.push((crate::language::tr("立即休眠","Sleep now"),Edit::Sleep)); }
    if menu::session_menu(target,point,rows).is_err() { error(crate::language::tr("无法打开会话菜单","Cannot open chat menu")); }
}

/// 阶段 1 规则 5：删除会话。只从工作台的列表与自有记录里移除，不删除本机三家 CLI 的原始会话文件；
/// 运行中、待审批或协作进行中的会话不删。已打开的页签一并关闭。
fn delete(target:Target)->std::result::Result<&'static str,&'static str> {
    use crate::language::tr;
    if let Some(e)=closed(target) {
        // 目录索引先落盘「已删除」，成功后才移除正文；任何一步失败都原样留在列表里，不报告已删除。
        if catalog::delete(&e.space,&e.agent,&e.id,"").is_err() {
            return Err(tr("删除未能写入本地记录，会话仍留在会话列表里，请稍后重试","Could not save the deletion. The chat stays in the list; try again."))
        }
        // 两栏的撤销关闭记录与内存副本一并清掉，快捷键不会再找回。
        crate::window::workspace::forget_recent(&e.space,&e.agent,&e.id);
        return Ok(tr("已从会话列表删除，CLI 原始记录未改动","Removed from the list. CLI files kept."))
    }
    with_app(target.pane,|a|a.delete_session(target.session)).unwrap_or(Err(tr("会话正忙，请重试","Chat busy. Try again.")))
}

pub(super) fn apply(target:Target,cmd:Edit) {
    if matches!(cmd,Edit::Delete) {
        match delete(target) { Ok(message)=>note(message,Tone::Good), Err(reason)=>note(reason,Tone::Warn) }
        access(|b|{ b.feed.peek=None; b.feed.shown.clear(); });
        refresh_panes();
        notify();
        return
    }
    if matches!(cmd,Edit::Name) {
        let name=with_app(target.pane,|a|(0..=a.sessions.others.len()).map(|i|a.slot(i))
            .find(|c|c.key==target.session).map(|c|a.slot_title(c).chars().take(48).collect::<String>())).flatten()
            .or_else(||closed(target).map(|e|if e.marks.name.is_empty() { e.title } else { e.marks.name }.chars().take(48).collect()));
        let Some(name)=name else { return error(crate::language::tr("会话已经关闭","Chat closed")) };
        if let Some((bar,edit))=access(|b|{
            b.editing=Some(target);
            b.feed.peek=None;
            b.chat_input.replace(&name);
            b.chat_input.hint(RENAME_HINT.0,RENAME_HINT.1);
            b.notice=crate::language::tr("清空恢复原名","Clear to restore the original name").into();
            (b.hwnd,b.chat_input.hwnd)
        }) { unsafe {
            redraw();
            let _=UpdateWindow(bar);
            let _=SetFocus(Some(edit));
            SendMessageW(edit,0xb1,Some(WPARAM(0)),Some(LPARAM(-1)));
        }}
        return
    }
    let mut tone=Tone::Good;
    if let Some(e)=closed(target) {
        // 已关闭的会话不在运行，只改目录里的标记。
        let message=match cmd {
            Edit::Pin(value)=>{ catalog::update(e.key,|m|{ m.pinned=value; if value { m.archived=false; } }); if value { crate::language::tr("会话已置顶","Chat pinned") } else { crate::language::tr("已取消置顶","Chat unpinned") } }
            // 移出归档时把最近活动记为此刻，下一次自动归档检查不会立刻又收回去。
            Edit::Archive(value)=>{
                if value { catalog::update(e.key,|m|{ m.archived=true; m.pinned=false; }); } else { catalog::unarchive(e.key); }
                if value { crate::language::tr("已归档","Archived") } else { crate::language::tr("已放回会话列表","Restored to chat list") }
            }
            _=>"",
        };
        access(|b|{ b.feed.peek=None; b.feed.shown.clear(); b.feed.top=0; });
        if !message.is_empty() { note(message,tone); }
        notify();
        return
    }
    // 阶段 1 规则 2：临时会话与空白页签不进长期列表，不能归档。
    if matches!(cmd,Edit::Archive(true)) && with_app(target.pane,|a|(0..=a.sessions.others.len()).map(|i|a.slot(i)).find(|c|c.key==target.session).is_some_and(|c|!archivable(a,c)))==Some(true) {
        note(crate::language::tr("临时会话和未发过消息的页签不进会话列表，不能归档","Temporary and blank tabs aren't listed and can't be archived"),Tone::Warn);
        return
    }
    let message=session(target,|c|match cmd {
        Edit::Name|Edit::Delete=>"",
        Edit::Pin(value)=>{
            c.marks.pinned=value;
            if value { c.marks.archived=false; }
            if value { crate::language::tr("会话已置顶","Chat pinned") } else { crate::language::tr("已取消置顶","Chat unpinned") }
        }
        Edit::Archive(value)=>{
            if value && c.temporary { tone=Tone::Warn; return crate::language::tr("临时会话不进会话列表，不能归档","Temporary chats aren't listed and can't be archived") }
            if value && (c.relay.live() || c.busy || c.queued() || c.loading || c.terminal.as_ref().is_some_and(|t|t.busy()) || c.tasks.pending().is_some()) { tone=Tone::Warn; return crate::language::tr("任务尚未结束，稍后再归档","Finish the current task before archiving") }
            c.marks.archived=value;
            if value { c.marks.pinned=false; }
            // 移出归档时把最近活动记为此刻，下一次自动归档检查不会立刻又收回去。
            else { c.activity.set(catalog::now()); }
            if value { crate::language::tr("已归档","Archived") } else { crate::language::tr("已放回会话列表","Restored to chat list") }
        }
        Edit::Sleep=>{
            if !c.sleep_if_idle() { tone=Tone::Warn; return crate::language::tr("会话状态已改变，暂时不能休眠","Chat changed. Cannot sleep now.") }
            crate::language::tr("已休眠，发送时恢复","Asleep. Send a message to resume.")
        }
    }).unwrap_or_else(||{ tone=Tone::Bad; crate::language::tr("会话已经关闭","Chat closed") });
    access(|b|{ b.feed.peek=None; b.feed.shown.clear(); b.feed.top=0; });
    note(message,tone);
    refresh_panes();
    notify();
}

/// 会话页的同一个输入框在搜索与改名之间切换，占位提示跟着切。
pub(super) const SEARCH_HINT:(&str,&str)=("会话或正文","Chats or text");
const RENAME_HINT:(&str,&str)=("新名称 · 留空恢复原名","New name · empty restores");

pub(super) fn finish(save:bool) {
    let Some((target,text,hwnd))=access(|b|{
        let target=b.editing.take()?;
        let text=b.chat_input.text();
        b.chat_input.replace(&b.feed.search);
        b.chat_input.hint(SEARCH_HINT.0,SEARCH_HINT.1);
        b.notice.clear();
        Some((target,text,b.hwnd))
    }).flatten() else { return };
    if save {
        let name=text.trim().chars().filter(|c|!c.is_control()).take(48).collect::<String>();
        if let Some(e)=closed(target) { catalog::update(e.key,|m|m.name=name); }
        else if session(target,|c|c.marks.name=name).is_none() { error(crate::language::tr("会话已经关闭","Chat closed")); }
        restore::changed();
        refresh_panes();
    }
    unsafe { let _=SetFocus(Some(hwnd)); }
    redraw();
}

pub(super) fn key_down(msg:&MSG,ctrl:bool)->bool {
    if access(|b|b.chat_input.hwnd)!=Some(msg.hwnd) || commands::composing(msg.hwnd) { return false }
    let editing=access(|b|b.editing.is_some())==Some(true);
    match msg.wParam.0 {
        13 if editing=>finish(true),
        27 if editing=>finish(false),
        27=>unsafe { let _=SetWindowTextW(msg.hwnd,w!("")); },
        13=>{
            // 阶段 1 规则 4：回车与点击第一条一致——已关闭的会话直接重新打开，有待处理的直达处理。
            // 搜索文字刚变、列表还没重画（缓存已清空）时按当前筛选现算第一条，不让回车落空。
            if let Some(row)=access(|b|b.feed.shown.first().cloned().or_else(||match b.tab() {
                Tab::Chats=>b.chats().into_iter().next(),
                Tab::Inbox=>b.items(true).into_iter().next(),
                _=>None,
            })).flatten() {
                run_action(if row.closed { Action::Reopen(row.target.session) } else { Action::Visit(row.assist.unwrap_or(row.target)) });
            }
        }
        65 if ctrl=>unsafe { SendMessageW(msg.hwnd,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); },
        _=>return false,
    }
    true
}

/// 等宽字体下按字符估算单行宽度：Maple Mono NF CN 的 ASCII 为 0.6em，中文等全角字符为 1.2em。
pub(super) fn span(text:&str,size:f32)->f32 {
    crate::style::mono_width(text,size)
}

/// 按钮宽度取开关两种标签中较宽的一个，切换时不跳动。
fn button_width(labels:[&str;2])->f32 {
    (span(labels[0],SIZE.get().small).max(span(labels[1],SIZE.get().small))+18.).ceil()
}

/// 列表顶栏右侧动作按钮（清除筛选、下一条、暂停/继续）的统一宽度，取各语言标签中最宽者。
pub(super) fn action_width()->f32 {
    use crate::language::tr;
    [tr("清除筛选","Clear filter"),tr("下一条","Next"),tr("继续更新","Resume"),tr("暂停更新","Pause")].into_iter()
        .map(|l|button_width([l;2])).fold(78.,f32::max)
}

/// 预览区顶栏两个按钮：[前往会话宽, 收起预览宽]。
pub(super) fn peek_widths()->[f32;2] {
    use crate::language::tr;
    [button_width([tr("前往会话","Open chat");2]).max(94.),button_width([tr("收起预览","Close preview");2]).max(78.)]
}

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum ChatButton { Scope, ScopeShort, Archive, Filters, Save, Cancel }

/// 会话页顶栏：搜索框和右侧按钮。绘制、输入框位置与点击共用。
pub(super) struct ChatBar { pub field:[f32;2],pub input:[f32;2],pub buttons:Vec<(f32,f32,ChatButton)> }

/// 搜索框里输入区至少保留的宽度。范围与归档按钮放不下时，范围改用短标签仍可一键切换，归档收进「⋯」筛选菜单。
pub(super) const CHAT_INPUT_MIN:f32=120.;
/// 搜索框左侧放大镜图标占用的宽度。
pub(super) const SEARCH_LEAD:f32=28.;

/// 筛选按钮放得下且输入区仍有 CHAT_INPUT_MIN 时平铺；否则用窄栏布局：短标签的范围按钮（仍是一键切换）加一个「⋯」筛选菜单。
pub(super) fn pick_filters(room:f32,full:&[(ChatButton,f32)],narrow:&[(ChatButton,f32)])->Vec<(ChatButton,f32)> {
    if room-full.iter().map(|v|v.1+4.).sum::<f32>()>=CHAT_INPUT_MIN { full.to_vec() } else { narrow.to_vec() }
}

impl Sidebar {
    pub(super) fn chat_label(&self,button:ChatButton)->&'static str {
        use crate::language::tr;
        match button {
            ChatButton::Scope=>self.feed.scope.label(),
            ChatButton::ScopeShort=>self.feed.scope.short(),
            ChatButton::Archive=>if self.feed.archived { tr("返回列表","Back") } else { tr("已归档","Archived") },
            ChatButton::Filters=>"⋯",
            ChatButton::Save=>tr("保存","Save"),
            ChatButton::Cancel=>tr("取消","Cancel"),
        }
    }

    pub(super) fn chat_active(&self,button:ChatButton)->bool {
        match button {
            ChatButton::Scope|ChatButton::ScopeShort=>self.feed.scope!=feed::Scope::Tree,
            ChatButton::Archive=>self.feed.archived,
            ChatButton::Filters=>self.feed.scope!=feed::Scope::Tree || self.feed.archived,
            ChatButton::Save=>true,
            ChatButton::Cancel=>false,
        }
    }

    pub(super) fn chat_bar(&self)->ChatBar {
        use crate::language::tr;
        let x=self.list_left()+10.;
        let end=self.list_left()+self.feed_width()-10.;
        // 搜索时用放大镜图标代替文字前缀，改名时保留「名称」提示。
        let lead=if self.editing.is_some() { (span(tr("名称","Name"),SIZE.get().small)+16.).ceil() } else { SEARCH_LEAD };
        // 范围按钮按三档中最宽的标签留位，切换时不跳动。
        let scope=feed::Scope::ALL.iter().map(|s|button_width([s.label();2])).fold(0.,f32::max);
        let full=[(ChatButton::Scope,scope),(ChatButton::Archive,button_width([tr("返回列表","Back"),tr("已归档","Archived")]))];
        let short=feed::Scope::ALL.iter().map(|s|button_width([s.short();2])).fold(0.,f32::max);
        let narrow=[(ChatButton::ScopeShort,short),(ChatButton::Filters,button_width(["⋯";2]).max(36.))];
        let list:Vec<(ChatButton,f32)>=if self.editing.is_some() {
            vec![(ChatButton::Save,button_width([tr("保存","Save");2])),(ChatButton::Cancel,button_width([tr("取消","Cancel");2]))]
        } else { pick_filters(end-x-lead,&full,&narrow) };
        let mut right=end;
        let mut buttons=Vec::new();
        for &(b,w) in list.iter().rev() {
            right-=w;
            buttons.push((right,w,b));
            right-=4.;
        }
        buttons.reverse();
        let field=[x,(right-x).max(1.)];
        ChatBar { field,input:[x+lead,(right-x-lead-6.).max(1.)],buttons }
    }

    pub(super) fn toggle_chat_filter(&mut self,button:ChatButton) {
        match button {
            ChatButton::Scope|ChatButton::ScopeShort=>self.feed.scope=self.feed.scope.next(),
            ChatButton::Archive=>{ self.feed.archived=!self.feed.archived; self.notice.clear(); }
            _=>return,
        }
        self.queue_search();
        self.feed.peek=None;
        self.feed.shown.clear();
        self.feed.top=0;
    }

    /// 阶段 1 规则 1：直接切到某个归属范围（窄栏的筛选菜单用）。
    pub(super) fn set_scope(&mut self,scope:feed::Scope) {
        self.feed.scope=scope;
        self.queue_search();
        self.feed.peek=None;
        self.feed.shown.clear();
        self.feed.top=0;
    }

    pub(super) fn chat_options(&self,x:f32,y:f32)->Option<Action> {
        let start=self.list_left();
        if self.editing.is_some() || self.tab()!=Tab::Chats || y<self.tree_y() || x<start+10. || x>=start+self.feed_width()-10. { return None }
        let row=self.feed.shown.get(((y-self.tree_y())/SIZE.get().item) as usize)?;
        Some(Action::ChatOptions(row.target,(x,y)))
    }

    pub(super) fn input_position(&mut self,dpi:u32)->Result<()> {
        if self.expanded() && self.tab()==Tab::Chats && self.feed_width()>0. {
            let [x,width]=self.chat_bar().input;
            self.chat_input.place(dpi,x,self.tree_y()-28.,width,21.)?;
        } else {
            if self.editing.take().is_some() {
                self.chat_input.replace(&self.feed.search);
                self.chat_input.hint(SEARCH_HINT.0,SEARCH_HINT.1);
                self.notice.clear();
            }
            self.chat_input.hide();
        }
        Ok(())
    }
}
