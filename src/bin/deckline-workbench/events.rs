//! 唤醒只提示有消息。事件内容和先后顺序始终从对应会话的同一个队列读取。
use crate::codex::Event;
use std::sync::{Arc,mpsc::{self,Sender,Receiver,SendError}};

pub trait Wake:Send+Sync {
    fn ready(&self,generation:usize);
}

#[derive(Default)]
pub struct Subscription {
    wake:Option<Arc<dyn Wake>>,
    generation:usize,
}

pub struct Publisher {
    tx:Sender<Event>,
    wake:Option<Arc<dyn Wake>>,
    generation:usize,
}

impl Subscription {
    pub fn new(wake:impl Wake+'static)->Self { Self { wake:Some(Arc::new(wake)),generation:0 } }

    pub fn channel(&mut self)->(Publisher,Receiver<Event>) {
        let (tx,rx)=mpsc::channel();
        self.generation=self.generation.wrapping_add(1);
        (Publisher { tx,wake:self.wake.clone(),generation:self.generation },rx)
    }

    pub fn current(&self,generation:usize)->bool { self.generation==generation }
}

impl Publisher {
    pub fn send(&self,event:Event)->Result<(),SendError<Event>> {
        // 生成中原有的轮询负责合批。服务退出可能发生在空闲期，必须主动唤醒。
        let closed=matches!(event,Event::Closed(_));
        self.tx.send(event)?;
        if closed && let Some(wake)=&self.wake { wake.ready(self.generation); }
        Ok(())
    }
}
