//! 历史列表只画当前工作区内由 Deckline 创建的会话，选中以后才读取正文。
use super::*;
use windows::Win32::System::Time::{FileTimeToSystemTime,SystemTimeToTzSpecificLocalTime};

const TOP: f32 = HEADER+56.;
const ROW: f32 = 42.;

fn capacity(h: f32) -> usize { ((h-COMPOSER-FOOT-TOP)/ROW).max(1.) as usize }

pub(super) fn updated(seconds: u64) -> String {
    let ticks = seconds.saturating_add(11_644_473_600).saturating_mul(10_000_000);
    let ft = FILETIME { dwLowDateTime:ticks as u32, dwHighDateTime:(ticks>>32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&ft,&mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None,&utc,&mut local).is_err() { return String::new() }
    }
    format!("{:04}-{:02}-{:02}  {:02}:{:02}",local.wYear,local.wMonth,local.wDay,local.wHour,local.wMinute)
}

#[derive(Default)]
pub(super) struct Sessions {
    pub others:Vec<chat::Chat>,
    pub active:usize,
    pub confirm:Option<usize>,
}

impl App {
    pub(super) fn connect(&mut self) {
        if self.chat.client.is_none() {
            self.chat.client=Some(self.sessions.others.iter().filter_map(|c|c.client.as_ref())
                .find_map(crate::codex::Client::fork).unwrap_or_else(crate::codex::Client::start));
        }
    }

    pub(super) fn occupied(&self) -> bool {
        self.chat.busy || !self.chat.id.is_empty() || !self.reader.history.questions.is_empty() ||
            !self.files.empty() || self.chat.can_swap() || self.chat.meter.next.is_some() || unsafe { GetWindowTextLengthW(self.draft.hwnd)>0 }
    }

    fn slot(&self,n:usize) -> &chat::Chat {
        let active=self.sessions.active;
        if n==active { &self.chat } else { &self.sessions.others[n-usize::from(n>active)] }
    }

    pub(super) fn create_slot(&mut self) -> bool {
        if !self.chat.active || self.chat.loading || self.details.is_some() { return false }
        self.sessions.others.push(chat::Chat::new());
        self.select_slot(self.sessions.others.len());
        true
    }

    pub(super) fn cycle(&mut self,reverse:bool) {
        if !self.chat.active || self.sessions.others.is_empty() { return }
        let len=self.sessions.others.len()+1;
        self.select_slot((self.sessions.active+if reverse { len-1 } else { 1 })%len);
    }

    pub(super) fn select_slot(&mut self,n:usize) {
        if !self.chat.active || self.chat.loading || self.details.is_some() { return }
        let active=self.sessions.active;
        self.chat.menu=false;
        self.chat.entries.clear();
        self.sessions.confirm=None;
        if n==active { self.draft.focus(false); return }
        self.chat.tasks.save_answer(&self.answer);
        self.chat.tasks.close();
        self.chat.meter.close();
        self.files.close();
        self.answer.clear();
        let mut next=self.sessions.others.remove(n-usize::from(n>active));
        let old=&mut self.chat;
        // 前台的 parked 存的是本地预览，后台的 parked 存的是各自的对话。
        // 切换时只交换所有权，不触碰本地输入框、不重读记录。
        std::mem::swap(&mut old.parked,&mut next.parked);
        std::mem::swap(&mut old.parked,&mut self.reader);
        std::mem::swap(&mut old.follow,&mut next.follow);
        std::mem::swap(&mut old.follow,&mut self.follow);
        std::mem::swap(&mut old.files,&mut next.files);
        std::mem::swap(&mut old.files,&mut self.files);
        std::mem::swap(&mut old.draft,&mut next.draft);
        std::mem::swap(&mut old.selection,&mut next.selection);
        let (a,b)=std::mem::replace(&mut old.selection,self.draft.selection());
        std::mem::swap(&mut old.query,&mut next.query);
        self.draft.replace(&std::mem::replace(&mut old.draft,self.draft.text()));
        self.draft.select(a,b);
        self.search.replace(&std::mem::replace(&mut old.query,self.search.text()));
        old.active=false;
        next.active=true;
        next.unread=false;
        let previous=std::mem::replace(old,next);
        self.sessions.others.insert(active-usize::from(n<active),previous);
        self.sessions.active=n;
        self.info.clear();
        self.poll_files();
        self.draft.focus(false);
    }

    fn close_slot(&mut self,n:usize) {
        if self.chat.loading || self.details.is_some() { return }
        if self.slot(n).busy { self.info="请先进入该会话停止生成".into(); return }
        if self.sessions.confirm!=Some(n) {
            self.sessions.confirm=Some(n);
            self.info="再次点击确认关闭。未发草稿和临时对话将丢弃，已保存的记录仍可打开".into();
            return
        }
        if n==self.sessions.active {
            if self.sessions.others.is_empty() { if !self.create_slot() { return } }
            else { self.select_slot(if n==0 { 1 } else { n-1 }); }
        }
        if self.sessions.active==n { return }
        let active=&mut self.sessions.active;
        self.sessions.others.remove(n-usize::from(n>*active));
        if n<*active { *active-=1; }
        self.sessions.confirm=None;
        self.chat.menu=false;
        self.info="已关闭会话".into();
    }

    pub(super) fn badge(&self) -> String {
        let others=&self.sessions.others;
        let live=self.chat.active;
        let pending=others.iter().filter(|c|c.tasks.pending().is_some()).count()+usize::from(!live && self.chat.tasks.pending().is_some());
        if pending>0 { return format!("待处理 {pending}") }
        let running=others.iter().filter(|c|c.busy).count()+usize::from(!live && self.chat.busy);
        if running>0 { return format!("后台 {running}") }
        if others.iter().any(|c|c.unread) || self.chat.unread { return "有新回复".into() }
        if others.is_empty() { "会话  ▾".into() } else { format!("会话 {} ▾",others.len()+1) }
    }

    fn row_count(&self) -> usize { self.sessions.others.len()+1+self.chat.entries.len() }

    pub(super) fn scroll_sessions(&mut self,h:f32,by:isize) {
        let max=self.row_count().saturating_sub(capacity(h));
        self.chat.top=self.chat.top.saturating_add_signed(by).min(max);
    }

    pub(super) fn sessions(&self,p:&Paint,w:f32,h:f32) {
        let chat=&self.chat;
        let f=p.fonts;
        p.fill(0.,HEADER,w,TOP-HEADER,PANEL);
        for (x,title) in [(16.,"＋ 只读会话"),(126.,"＋ 只读临时"),(236.,"＋ 逐次审批")] {
            p.fill(x,HEADER+12.,102.,32.,if x==16. { QUESTION } else { SURFACE });
            p.label(x+12.,HEADER+18.,88.,title,&f.bold,if chat.loading { MUTED } else { ACCENT });
        }
        let note=if chat.loading { "正在打开对话…" } else if chat.listing { "正在读取历史…" } else { "Ctrl+Tab  切换已打开会话" };
        p.label(350.,HEADER+18.,w-366.,note,&f.small,MUTED);
        let opened=self.sessions.others.len()+1;
        for (n,i) in (chat.top..self.row_count()).take(capacity(h)).enumerate() {
            let y=TOP+n as f32*ROW;
            if i==self.sessions.active { p.fill(0.,y,w,ROW,QUESTION); p.fill(0.,y,3.,ROW,ACCENT); }
            p.fill(0.,y+ROW-1.,w,1.,LINE);
            if i>=opened {
                let item=&chat.entries[i-opened];
                p.label(16.,y+10.,64.,if chat.has_draft(&item.id) { "草稿" } else { "历史" },&f.small,MUTED);
                p.label(82.,y+10.,w-244.,&item.title,&f.bold,TEXT);
                p.label(w-150.,y+10.,137.,&updated(item.updated),&f.small,MUTED);
                continue
            }
            let c=self.slot(i);
            let reader=if c.active { &self.reader } else { &c.parked };
            let mode=if c.temporary { "临时" } else if c.review { "审批" } else { "只读" };
            let title=reader.history.questions.first().map(|(_,s)|s.as_str()).unwrap_or("新对话");
            let (status,color)=if c.stopping { ("停止中",MUTED) } else if let Some(label)=c.tasks.pending() { (label,ACCENT) }
                else if c.busy { ("生成中",POS) } else if c.disconnected { ("已断开",NEG) }
                else if c.unread { ("新回复",ACCENT) } else if c.active { ("当前",ACCENT) }
                else if !c.draft.is_empty() || !c.files.empty() { ("有草稿",TEXT) } else { ("已打开",MUTED) };
            p.label(16.,y+10.,64.,&format!("{} · {mode}",i+1),&f.small,if c.active { ACCENT } else { MUTED });
            p.label(82.,y+10.,w-304.,title,&f.bold,TEXT);
            p.label(w-214.,y+10.,120.,status,&f.small,color);
            if !c.busy {
                let confirm=self.sessions.confirm==Some(i);
                p.fill(w-88.,y+6.,72.,30.,if confirm { QUESTION } else { SURFACE });
                p.label(w-78.,y+10.,62.,if confirm { "确认关闭" } else { "   关闭" },&f.small,if confirm { ACCENT } else { MUTED });
            }
        }
        let count=self.row_count() as f32;
        if count>capacity(h) as f32 {
            let span=h-COMPOSER-FOOT-TOP;
            let thumb=(span*capacity(h) as f32/count).max(10.);
            p.fill(w-6.,TOP+(span-thumb)*chat.top as f32/(count-capacity(h) as f32),4.,thumb,TRACK);
        }
    }

    pub(super) fn pick_session(&mut self,hwnd:HWND,x:f32,y:f32,h:f32) {
        if self.chat.loading || self.details.is_some() { return }
        if (HEADER+12. ..HEADER+44.).contains(&y) {
            let mode=if (16. ..118.).contains(&x) { 0 } else if (126. ..228.).contains(&x) { 1 }
                else if (236. ..338.).contains(&x) { 2 } else { return };
            if self.occupied() && !self.create_slot() { return }
            if mode==2 { self.review_thread(); } else { self.fresh(mode==1); }
        } else if y>=TOP {
            let n=((y-TOP)/ROW) as usize;
            let i=self.chat.top+n;
            if n>=capacity(h) || i>=self.row_count() { return }
            if i<=self.sessions.others.len() {
                let w=self.size.0 as f32/self.scale;
                if (w-88. ..w-16.).contains(&x) { self.close_slot(i); }
                else { self.select_slot(i); }
            } else {
                let row=&self.chat.entries[i-self.sessions.others.len()-1];
                self.browse(hwnd,Some(row.clone()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_keeps_order_selection_and_attachments() {
        let hwnd=create().unwrap();
        let mut app=App::new(hwnd).unwrap();
        app.draft.replace("留在本地");
        app.switch(true);
        app.fresh(true);
        app.chat.id="one".into();
        app.reader=Reader::new(History::demo(30));
        app.reader.jump(app.reader.history.questions[10].0);
        app.draw(hwnd).unwrap();
        let question=app.reader.reading_question();
        app.draft.replace("甲😀乙");
        app.paste_text("第一条".repeat(600)).unwrap();
        app.draft.select(1,3);
        app.search.replace("查找第一条");
        app.chat.busy=true;
        app.chat.menu=true;
        app.pick_session(hwnd,22.,HEADER+20.,760.);
        assert_eq!(app.sessions.active,1);
        assert!(!app.chat.temporary && app.files.empty() && app.draft.text().is_empty());
        assert_eq!(app.badge(),"后台 1");
        app.draft.replace("第二条");
        app.chat.id="two".into();
        assert!(app.create_slot());
        app.chat.id="three".into();
        app.cycle(false);
        assert!(app.chat.busy && app.chat.temporary);
        assert_eq!(app.draft.selection(),(1,3));
        assert_eq!(app.reader.reading_question(),question);
        assert_eq!(app.search.text(),"查找第一条");
        assert!(app.files.prepare(&app.draft.text()).unwrap().0.text.ends_with(&"第一条".repeat(600)));
        app.chat.menu=true;
        app.draw(hwnd).unwrap();
        app.close_slot(0);
        assert_eq!(app.sessions.others.len(),2);
        app.select_slot(1);
        assert_eq!(app.draft.text(),"第二条");
        assert_eq!([app.slot(0).id.as_str(),app.slot(1).id.as_str(),app.slot(2).id.as_str()],["one","two","three"]);
        app.close_slot(1);
        assert_eq!(app.sessions.confirm,Some(1));
        let (_tx,rx)=mpsc::channel();
        app.details=Some(rx);
        app.close_slot(1);
        assert_eq!(app.sessions.others.len(),2);
        assert!(!app.create_slot());
        app.details=None;
        app.close_slot(1);
        assert_eq!(app.chat.id,"one");
        assert_eq!(app.slot(1).id,"three");
        app.switch(false);
        assert_eq!(app.draft.text(),"留在本地");
        app.switch(true);
        assert_eq!(app.draft.selection(),(1,3));
        app.chat.busy=false;
        app.close_slot(1);
        app.close_slot(1);
        app.close_slot(0);
        app.close_slot(0);
        assert!(app.chat.id.is_empty() && app.files.empty() && app.sessions.others.is_empty());
        drop(app);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }
}
