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

impl App {
    pub(super) fn scroll_sessions(&mut self,h: f32,by: isize) {
        let max = self.chat.entries.len().saturating_sub(capacity(h));
        self.chat.top = self.chat.top.saturating_add_signed(by).min(max);
    }

    pub(super) fn sessions(&self, p: &Paint, w:f32, h:f32) {
        let chat = &self.chat;
        let f = p.fonts;
        p.fill(0.,HEADER,w,TOP-HEADER,PANEL);
        for (x,title) in [(16.,"＋ 只读会话"),(126.,"＋ 只读临时"),(236.,"＋ 逐次审批")] {
            p.fill(x,HEADER+12.,102.,32.,if x==16. { QUESTION } else { SURFACE });
            p.label(x+12.,HEADER+18.,88.,title,&f.bold,if chat.loading { MUTED } else { ACCENT });
        }
        let note = if chat.temporary && !chat.id.is_empty() { "切换会结束当前临时会话" } else { "当前工作区   /   按最近使用排序" };
        p.label(350.,HEADER+18.,w-366.,note,&f.small,MUTED);
        if chat.loading || chat.entries.is_empty() {
            let label = if !chat.loading && chat.status.starts_with("本工作区共") { "还没有保存的会话，点「新会话」开始。" } else { &chat.status };
            p.label(20.,TOP+10.,w-40.,label,&f.body,MUTED);
            return
        }
        for (n,item) in chat.entries.iter().skip(chat.top).take(capacity(h)).enumerate() {
            let y = TOP + n as f32*ROW;
            let current = item.id==chat.id && !chat.disconnected;
            if current { p.fill(0.,y,w,ROW,QUESTION); p.fill(0.,y,3.,ROW,ACCENT); }
            p.fill(0.,y+ROW-1.,w,1.,LINE);
            p.label(16.,y+10.,60.,if current { "当前" } else if chat.has_draft(&item.id) { "草稿" } else { "继续" },&f.small,if current { ACCENT } else { MUTED });
            p.label(78.,y+10.,w-244.,&item.title,&f.bold,TEXT);
            p.label(w-150.,y+10.,137.,&updated(item.updated),&f.small,MUTED);
        }
        let count = chat.entries.len() as f32;
        if count>capacity(h) as f32 {
            let span = h-COMPOSER-FOOT-TOP;
            let thumb = (span*capacity(h) as f32/count).max(10.);
            p.fill(w-6.,TOP+(span-thumb)*chat.top as f32/(count-capacity(h) as f32),4.,thumb,TRACK);
        }
    }

    pub(super) fn pick_session(&mut self,hwnd:HWND,x:f32,y:f32,h:f32) {
        if self.chat.loading { return }
        if (HEADER+12. ..HEADER+44.).contains(&y) {
            if (16. ..118.).contains(&x) { self.fresh(false); }
            if (126. ..228.).contains(&x) { self.fresh(true); }
            if (236. ..338.).contains(&x) { self.review_thread(); }
        } else if y>=TOP {
            let index = ((y-TOP)/ROW) as usize;
            if index<capacity(h) && let Some(row) = self.chat.entries.get(self.chat.top+index) {
                self.browse(hwnd,Some(row.id.clone()));
            }
        }
    }
}
