//! 会话与本地预览分开保管。切换时交换阅读器、草稿、查找内容，绝不把预览文件拼到请求里。
use super::*;
use crate::codex::{Client,Entry,Event};
use std::collections::{HashMap,VecDeque};

type Draft=(String,attachments::Attachments);

// 还没有服务端编号时，各模式也必须分开，避免将临时内容带入保存会话。
fn note_key(id:&str,temporary:bool,review:bool) -> &str {
    if !id.is_empty() { id } else if temporary { ":temporary" } else if review { ":review" } else { ":new" }
}
use std::sync::mpsc::TryRecvError;

pub(super) const POLL: usize = 2;

#[derive(Default)]
struct Note {
    next:Option<crate::codex::usage::Settings>,
    draft: String,
    files: attachments::Attachments,
    spare: VecDeque<Draft>,
    query: String,
    question: Option<usize>,
}

pub(super) struct Chat {
    pub active: bool,
    pub busy: bool,
    pub stopping: bool,
    pub status: String,
    pub meter: meter::Meter,
    pub temporary: bool,
    pub review: bool,
    pub tasks: tasks::Tasks,
    pub menu: bool,
    pub loading: bool,
    pub entries: Vec<Entry>,
    pub top: usize,
    pub id: String,
    notes: HashMap<String,Note>,
    pub disconnected: bool,
    pub(super) client: Option<Client>,
    parked: Reader,
    unsent: Option<Draft>,
    draft: String,
    files: attachments::Attachments,
    spare: VecDeque<Draft>,
    query: String,
    follow: bool,
}

impl Chat {
    pub fn can_swap(&self) -> bool { self.active && !self.menu && !self.busy && !self.spare.is_empty() }

    pub fn has_draft(&self,id:&str) -> bool {
        self.notes.get(id).is_some_and(|note| !note.draft.is_empty() || !note.files.empty() || !note.spare.is_empty())
    }

    pub fn new() -> Self {
        Self {
            active:false, busy:false, stopping:false, status:"发送或查看模型时连接 Codex".into(), meter:Default::default(), client:None,
            review:false,tasks:Default::default(),
            unsent:None,spare:Default::default(),files:Default::default(),parked:Reader::new(History::welcome(false)), draft:String::new(), query:String::new(), follow:false,
            temporary:false,menu:false,loading:false,entries:Vec::new(),top:0,id:String::new(),notes:HashMap::new(),disconnected:false,
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(client) = self.client.take() { client.shutdown(); }
    }
}

impl App {
    pub(super) fn change_thread(&mut self, id: String, model: String, history: History, temporary: bool) {
        self.activate(id,model,history,temporary,false);
    }

    fn activate(&mut self,id:String,model:String,mut history:History,temporary:bool,review:bool) {
        let chat = &mut self.chat;
        self.files.close();
        if !chat.temporary || chat.id.is_empty() {
            chat.notes.insert(note_key(&chat.id,chat.temporary,chat.review).into(),Note {
                spare:std::mem::take(&mut chat.spare),
                next:chat.meter.next.take(),
                files:std::mem::take(&mut self.files),draft:self.draft.text(),query:self.search.text(),question:self.reader.reading_question(),
            });
        }
        let note = chat.notes.remove(note_key(&id,temporary,review)).unwrap_or_default();
        chat.spare=note.spare;
        chat.meter.reset(std::mem::take(&mut history.last),model,note.next);
        self.files=note.files;
        self.draft.replace(&note.draft);
        self.search.replace(&note.query);
        self.reader = Reader::new(history);
        if let Some(i) = note.question.filter(|&i| i<self.reader.history.questions.len()) {
            self.reader.jump(self.reader.history.questions[i].0);
            self.reader.nav_top = i.saturating_sub(2);
        } else { self.reader.tail(); }
        chat.id = id;
        chat.review=review;
        chat.tasks=Default::default();
        self.answer.clear();
        chat.temporary = temporary;
        chat.disconnected = false;
        chat.menu = false;
        self.info.clear();
        chat.status = if chat.id.is_empty() { "发送时连接中文版 Codex" } else { "已打开，发送时继续原会话" }.into();
        self.poll_files();
        self.draft.focus(false);
    }

    pub(super) fn fresh(&mut self, temporary: bool) {
        if self.chat.loading || self.chat.busy { return }
        if let Some(c) = &self.chat.client { c.new_thread(); }
        self.change_thread(String::new(),String::new(),History::welcome(temporary),temporary);
    }

    pub(super) fn review_thread(&mut self) {
        if self.chat.loading || self.chat.busy { return }
        if let Some(c)=&self.chat.client { c.new_thread(); }
        self.activate(String::new(),String::new(),History::review(),false,true);
    }

    pub(super) fn browse(&mut self, hwnd: HWND, id: Option<String>) {
        self.files.close();
        self.chat.meter.close();
        self.chat.tasks.save_answer(&self.answer);
        self.chat.tasks.close();
        if self.chat.loading || self.chat.busy || self.details.is_some() {
            self.info = "请等当前操作结束后再切换会话".into();
            return
        }
        if (self.chat.menu && id.is_none()) || (id.as_ref()==Some(&self.chat.id) && !self.chat.disconnected) {
            self.chat.menu=false;
            self.chat.status=if self.chat.disconnected { "服务已断开，请重新打开会话列表" } else { "可以继续对话" }.into();
            return
        }
        let chat = &mut self.chat;
        if unsafe { SetTimer(Some(hwnd),POLL,16,None) }==0 {
            self.info = "窗口无法接收会话信息".into();
            return
        }
        chat.menu=true;
        chat.loading=true;
        chat.top=0;
        let client = chat.client.get_or_insert_with(Client::start);
        let sent = if let Some(key) = id {
            chat.status="正在读取对话记录…".into();
            client.resume(key)
        } else {
            chat.entries.clear();
            chat.status="正在读取本工作区的会话…".into();
            client.list()
        };
        if !sent {
            chat.loading=false;
            chat.meter.loading=false;
            chat.meter.stale=true;
            chat.client=None;
            chat.disconnected=!chat.id.is_empty();
            chat.status="服务已退出，请重新打开会话列表".into();
            unsafe { let _ = KillTimer(Some(hwnd),POLL); }
        }
    }

    pub(super) fn switch(&mut self, live: bool) {
        if live==self.chat.active { return }
        if self.chat.loading { self.info="请等待会话加载完成".into(); return }
        if self.replay.is_some() || self.loading.is_some() || self.details.is_some() {
            self.info = "请先停止回放或等待文件读完".into();
            return
        }
        let chat = &mut self.chat;
        chat.menu = false;
        chat.meter.close();
        chat.tasks.save_answer(&self.answer);
        chat.tasks.close();
        self.files.close();
        std::mem::swap(&mut self.files,&mut chat.files);
        std::mem::swap(&mut self.reader,&mut chat.parked);
        std::mem::swap(&mut self.follow,&mut chat.follow);
        self.draft.replace(&std::mem::replace(&mut chat.draft,self.draft.text()));
        self.search.replace(&std::mem::replace(&mut chat.query,self.search.text()));
        self.info.clear();
        chat.active = live;
        self.draft.focus(false);
    }

    pub(super) fn swap_draft(&mut self) {
        if !self.chat.can_swap() { return }
        let Some((text,files))=self.chat.spare.pop_front() else { return };
        self.files.close();
        let current=self.draft.text();
        if !current.is_empty() || !self.files.empty() {
            self.chat.spare.push_back((current,std::mem::take(&mut self.files)));
        }
        self.draft.replace(&text);
        self.files=files;
        self.poll_files();
        self.draft.focus(false);
    }

    pub(super) fn submit(&mut self, hwnd: HWND) {
        if !self.chat.active { self.trial(hwnd); return }
        if self.chat.menu || self.chat.loading { self.info="请先选择会话或返回对话".into(); return }
        if self.chat.disconnected { self.info="连接已断开，请从会话列表恢复或新建".into(); return }
        self.info.clear();
        if self.chat.busy {
            if let Some(client) = &self.chat.client {
                client.stop();
                self.chat.tasks.save_answer(&self.answer);
                self.chat.tasks.close();
                self.chat.stopping = true;
                self.chat.status = "正在停止…".into();
            }
            return
        }
        let draft=self.draft.text();
        let (prompt,summary)=match self.files.prepare(&draft) {
            Ok(data)=>data,
            Err(e)=>{ self.info=e; self.draft.focus(false); return }
        };
        if !prompt.images.is_empty() && self.chat.meter.text_only() {
            self.info="所选模型只支持文字，请换模型或移除图片".into();
            return
        }
        if unsafe { SetTimer(Some(hwnd),POLL,16,None) }==0 {
            self.info = "窗口无法接收回复，消息未发送".into();
            return
        }
        let client = self.chat.client.get_or_insert_with(Client::start);
        if !client.send(prompt,self.chat.temporary,self.chat.review,self.chat.meter.next.clone()) {
            self.chat.client = None;
            self.chat.meter.loading=false;
            self.chat.disconnected = !self.chat.id.is_empty();
            self.chat.status = "连接已断开，请从会话列表恢复或新建".into();
            unsafe { let _ = KillTimer(Some(hwnd),POLL); }
            return
        }
        let first = self.chat.id.is_empty();
        self.chat.meter.begin();
        self.chat.tasks=Default::default();
        self.files.close();
        self.chat.unsent=Some((draft,std::mem::take(&mut self.files)));
        self.reader.begin(&summary,"Codex");
        self.chat.busy = true;
        self.chat.stopping = false;
        self.chat.status = if first { "正在连接 Codex…" } else { "正在发送…" }.into();
        self.follow = true;
        self.draft.clear();
        self.poll_files();
        self.draft.focus(false);
    }

    fn restore_unsent(&mut self) {
        let chat=&mut self.chat;
        let Some((draft,files))=chat.unsent.take() else { return };
        if chat.active && self.files.empty() && self.draft.text().is_empty() {
            self.files=files;
            self.draft.replace(&draft);
        } else if !chat.active && chat.files.empty() && chat.draft.is_empty() {
            chat.files=files;
            chat.draft=draft;
        } else {
            chat.spare.push_front((draft,files));
            chat.status="上条未发出，点「换草稿」查看".into();
        }
    }

    pub(super) fn poll(&mut self, hwnd: HWND) -> bool {
        if !self.chat.busy && !self.chat.loading && !self.chat.meter.loading { return false }
        let mut update = self.chat.meter.tick() && self.chat.active;
        let mut stopped = false;
        let running = self.chat.busy;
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
                Event::Models(models) => {
                    if matches!(chat.meter.tab,meter::Tab::Effort(_)) { chat.meter.tab=meter::Tab::Models; }
                    chat.meter.models=models;
                }
                Event::Defaults(defaults) => chat.meter.defaults=defaults,
                Event::Limits(snapshot) => {
                    chat.meter.stale=snapshot.is_none();
                    if let Some(limits)=snapshot { chat.meter.limits=limits; }
                }
                Event::Rolling(update) => chat.meter.limits.merge(update),
                Event::Inspected => {
                    chat.meter.loading=false;
                    if !chat.busy && chat.id.is_empty() && !chat.loading {
                        chat.status=if chat.meter.stale { "额度未刷新，可稍后重试" } else { "发送时新建会话" }.into();
                    }
                }
                Event::Usage(usage) => chat.meter.last.tokens=Some(usage),
                Event::Duration(ms) => chat.meter.last.duration=Some(ms),
                Event::Rerouted(model) => chat.meter.routed=model,
                Event::Settings(actual) => {
                    if chat.meter.confirm(actual) && chat.active {
                        self.info="服务返回的设置与选择不同，已显示实际设置".into();
                    }
                }
                Event::Request(request,history) => {
                    chat.tasks.push(request,*history);
                }
                Event::Resolved(request) => {
                    if chat.tasks.resolve(&request) {
                        self.answer.clear();
                        if chat.active && !chat.stopping { chat.status="请求已处理，等待 Codex 继续".into(); }
                    }
                }
                Event::Plan(plan) => chat.tasks.plan(plan),
                Event::Listed(entries) => {
                    chat.loading = false;
                    chat.status = format!("本工作区共 {} 条已保存会话",entries.len());
                    chat.entries = entries;
                }
                Event::NotLoaded(e) => { chat.loading=false; chat.status=e; }
                Event::Restored { id,model,history } => {
                    chat.loading = false;
                    if !chat.meter.loading { unsafe { let _ = KillTimer(Some(hwnd),POLL); } }
                    self.change_thread(id,model,*history,false);
                    return true
                }
                Event::Ready { model,effort,id } => {
                    chat.id = id;
                    chat.meter.last.settings=crate::codex::usage::Settings { model,effort };
                    if !chat.stopping { chat.status = "已连接，正在发送…".into(); }
                }
                Event::Running => { chat.unsent=None; if !chat.stopping { chat.status = "正在处理…".into(); } }
                Event::Activity(s) => {
                    if s.starts_with("停止失败") { chat.stopping=false; }
                    if !chat.stopping { chat.status=s; }
                }
                Event::Text(chunk) => { text.push_str(&chunk); continue }
                Event::Tool(op) => {
                    chat.tasks.record(op.state);
                    if !chat.stopping { chat.status=op.title.lines().next().unwrap_or("").into(); }
                    let (reader,follow) = if chat.active { (&mut self.reader,self.follow) } else { (&mut chat.parked,chat.follow) };
                    if !text.is_empty() { reader.append(&text,follow); text.clear(); }
                    reader.operation(op,follow);
                }
                Event::Done => { chat.unsent=None; chat.busy=false; chat.status=chat.tasks.summary(); }
                Event::Stopped => {
                    stopped=true;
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
                    chat.disconnected = !chat.id.is_empty();
                    chat.loading=false;
                    if chat.busy { text.push_str(&format!("\n连接失败 · {error}")); }
                    chat.busy=false;
                    chat.client=None;
                    chat.meter.loading=false;
                    chat.meter.stale=true;
                    chat.status=format!("连接失败 · {error}");
                }
            }
            update=true;
            if !chat.busy && !chat.loading && !chat.meter.loading {
                chat.stopping=false;
                unsafe { let _ = KillTimer(Some(hwnd),POLL); }
                break
            }
        }
        let (reader,follow) = if self.chat.active { (&mut self.reader,self.follow) } else { (&mut self.chat.parked,self.chat.follow) };
        if !text.is_empty() { update |= reader.append(&text,follow); }
        if running && !self.chat.busy {
            self.chat.meter.finish();
            self.chat.stopping=false;
            reader.finish(stopped);
            self.restore_unsent();
            self.chat.tasks.finish();
            self.answer.clear();
        }
        update
    }
}

#[cfg(test)]
#[test]
fn failed_send_keeps_both_drafts() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.paste_text("第一条".repeat(500)).unwrap();
    app.chat.unsent=Some((app.draft.text(),std::mem::take(&mut app.files)));
    app.draft.replace("第二条");
    app.switch(false);
    app.restore_unsent();
    assert!(app.files.empty() && app.draft.text().is_empty());
    app.switch(true);
    assert!(app.chat.can_swap());
    assert_eq!(app.draft.text(),"第二条");
    app.swap_draft();
    assert_eq!(app.files.prepare(&app.draft.text()).unwrap().0.text,"第一条".repeat(500));
    app.swap_draft();
    assert_eq!(app.draft.text(),"第二条");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
