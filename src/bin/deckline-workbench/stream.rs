//! 工具停止追加后才压缩。读者取得原文或压缩块的独立引用，压缩、展开都不持锁。
use crate::block::StreamBlock;
use std::sync::{Arc,LazyLock,Mutex,Weak,mpsc};

#[cfg(test)]
#[test]
fn deep_low_repetition_releases_an_oversized_receive_buffer() {
    let mut text=String::with_capacity(2*1024*1024);
    let mut next=31u32;
    for _ in 0..1024*1024 {
        next^=next<<13;
        next^=next>>17;
        next^=next<<5;
        text.push((33+(next%85) as u8) as char);
    }
    let original=Arc::new(text);
    let frozen=Sealed::new(original.clone());
    let start=std::time::Instant::now();
    let retained=loop {
        let bytes=match &*frozen.0.lock().unwrap() {
            Body::Packed(b)=>b.capacity(),
            Body::Plain(s)=>s.capacity(),
        };
        if bytes<=original.len() || start.elapsed().as_secs()>=3 { break bytes }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    eprintln!("保存前 {}，保存后 {retained}",original.capacity());
    assert!(retained<=original.len());
    assert_eq!(frozen.read().unwrap().as_str(),original.as_str());
}

#[derive(Clone)]
enum Body {
    Plain(Arc<String>),
    Packed(Arc<StreamBlock>),
}

#[derive(Clone)]
pub(super) struct Sealed(Arc<Mutex<Body>>);

type Job=Weak<Mutex<Body>>;

// 全窗口共用一个阻塞等待的工作线程。队列不延长已关闭会话的寿命，繁忙时直接保留原文。
static WORKER:LazyLock<Option<mpsc::SyncSender<Job>>>=LazyLock::new(||{
    let (tx,rx)=mpsc::sync_channel::<Job>(64);
    std::thread::Builder::new().name("tool-output".into()).spawn(move ||{
        while let Ok(job)=rx.recv() {
            let Some(slot)=job.upgrade() else { continue };
            let Body::Plain(text)=slot.lock().unwrap().clone() else { continue };
            let replacement=if let Some(block)=StreamBlock::compress(&text) {
                Body::Packed(Arc::new(block))
            } else if text.capacity()>text.len() {
                // 压不小也去掉接收增量时预留的空间。不改正在展开或复制的那份快照。
                Body::Plain(Arc::new(text.as_str().to_owned()))
            } else { continue };
            *slot.lock().unwrap()=replacement;
        }
    }).ok()?;
    Some(tx)
});

impl Sealed {
    pub(super) fn new(text:Arc<String>)->Self {
        let slot=Arc::new(Mutex::new(Body::Plain(text)));
        if let Some(tx)=WORKER.as_ref() { let _=tx.try_send(Arc::downgrade(&slot)); }
        Self(slot)
    }

    pub(super) fn read(&self)->Result<Arc<String>,String> {
        let body=self.0.lock().unwrap().clone();
        match body {
            Body::Plain(text)=>Ok(text),
            Body::Packed(block)=>block.unpack().map(Arc::new).ok_or_else(||crate::language::tr("无法解压工具输出","Could not unpack the tool output").into()),
        }
    }
}
