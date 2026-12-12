//! 会话与本地预览分开保管。切换时交换阅读器、草稿、查找内容，绝不把预览文件拼到请求里。
use super::*;
use crate::codex::{Client,Event};
use std::sync::mpsc::TryRecvError;

pub(super) const POLL: usize = 2;

pub(super) struct Chat {
    pub active: bool,
    pub busy: bool,
    pub stopping: bool,
    pub status: String,
    pub model: String,
    client: Option<Client>,
    parked: Reader,
    draft: String,
    query: String,
    follow: bool,
}

impl Chat {
    pub fn new() -> Self {
        Self {
            active:false, busy:false, stopping:false, status:"发送时连接中文版 Codex".into(), model:String::new(), client:None,
            parked:Reader::new(History::welcome()), draft:String::new(), query:String::new(), follow:false,
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(client) = self.client.take() { client.shutdown(); }
    }
}

impl App {
    pub(super) fn switch(&mut self, live: bool) {
        if live==self.chat.active { return }
        if self.replay.is_some() || self.loading.is_some() || self.details.is_some() {
            self.info = "请先停止回放或等待文件读完".into();
            return
        }
        let chat = &mut self.chat;
        std::mem::swap(&mut self.reader,&mut chat.parked);
        std::mem::swap(&mut self.follow,&mut chat.follow);
        self.draft.replace(&std::mem::replace(&mut chat.draft,self.draft.text()));
        self.search.replace(&std::mem::replace(&mut chat.query,self.search.text()));
        self.info.clear();
        chat.active = live;
        self.draft.focus(false);
    }

    pub(super) fn submit(&mut self, hwnd: HWND) {
        if !self.chat.active { self.trial(hwnd); return }
        self.info.clear();
        if self.chat.busy {
            if let Some(client) = &self.chat.client {
                client.stop();
                self.chat.stopping = true;
                self.chat.status = "正在停止…".into();
            }
            return
        }
        let prompt = self.draft.text();
        if prompt.trim().is_empty() {
            self.info = "请输入要发送的内容".into();
            self.draft.focus(false);
            return
        }
        if unsafe { SetTimer(Some(hwnd),POLL,16,None) }==0 {
            self.info = "窗口无法接收回复，消息未发送".into();
            return
        }
        let client = self.chat.client.get_or_insert_with(Client::start);
        if !client.send(prompt.clone()) {
            self.chat.client = None;
            self.chat.model.clear();
            self.chat.status = "连接已断开，再次发送将新建会话".into();
            unsafe { let _ = KillTimer(Some(hwnd),POLL); }
            return
        }
        let first = self.chat.model.is_empty();
        self.reader.begin(&prompt,if first { "Codex    /    新临时会话" } else { "Codex" });
        self.chat.busy = true;
        self.chat.stopping = false;
        self.chat.status = if first { "正在连接 Codex…" } else { "正在发送…" }.into();
        self.follow = true;
        self.draft.clear();
        self.draft.focus(false);
    }

    pub(super) fn poll(&mut self, hwnd: HWND) -> bool {
        if !self.chat.busy { return false }
        let mut update = false;
        let mut text = String::new();
        // 每次合并一批增量，给键盘、滚轮和窗口重绘留出时间。
        for _ in 0..64 {
            let Some(client) = self.chat.client.as_ref() else { break };
            let event = match client.events.try_recv() {
                Ok(e) => e,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => Event::Closed("服务已断开".into()),
            };
            let chat = &mut self.chat;
            match event {
                Event::Ready(model) => {
                    chat.model = model;
                    if !chat.stopping { chat.status = "已连接，正在发送…".into(); }
                }
                Event::Running => if !chat.stopping { chat.status = "正在处理…".into(); },
                Event::Activity(s) => {
                    if s.starts_with("停止失败") { chat.stopping=false; }
                    if !chat.stopping { chat.status=s; }
                }
                Event::Text(chunk) => { text.push_str(&chunk); continue }
                Event::Done => { chat.busy=false; chat.status="已完成".into(); }
                Event::Stopped => {
                    chat.busy=false;
                    chat.status="已停止".into();
                    text.push_str("\n〔本轮已停止〕");
                }
                Event::Failed(error) => {
                    chat.busy=false;
                    chat.status="本轮失败".into();
                    text.push_str(&format!("\n请求失败 · {error}"));
                }
                Event::Closed(error) => {
                    chat.busy=false;
                    chat.client=None;
                    chat.model.clear();
                    chat.status="连接已断开，再次发送将新建会话".into();
                    text.push_str(&format!("\n连接失败 · {error}"));
                }
            }
            update=true;
            if !chat.busy {
                chat.stopping=false;
                unsafe { let _ = KillTimer(Some(hwnd),POLL); }
                break
            }
        }
        if !text.is_empty() {
            if self.chat.active { update |= self.reader.append(&text,self.follow); }
            else { self.chat.parked.append(&text,self.chat.follow); }
        }
        update
    }
}
