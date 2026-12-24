//! 只认后台收到 Done 后封存的本轮结果。普通历史里的最后一条文本可能属于上一轮。
use crate::{codex::Event,protected::protect,wire::{Data,Wire,MAX_FRAME}};
use std::{fs,io::{self,Write},path::PathBuf};

fn folder()->io::Result<PathBuf> {
    // 测试不往用户自己的派单记录里写。
    if cfg!(test) { return Ok(std::env::temp_dir().join(format!("deckline-orders-{}",std::process::id()))) }
    let dir=std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute()).ok_or(io::ErrorKind::InvalidInput)?;
    Ok(dir.join("Deckline/Workbench/Orders"))
}

// 每个派单步骤在启动模型前抢占一次。即使读回备份现场也不能再次提交。
pub fn claim(tag:&str)->io::Result<()> {
    let dir=folder()?;
    fs::create_dir_all(&dir)?;
    if tag.len()>80 || !tag.bytes().all(|b|b.is_ascii_hexdigit() || b==b'-') { return Err(io::ErrorKind::InvalidInput.into()) }
    fs::File::create_new(dir.join(format!("{tag}.sent")))?.sync_all()
}

pub fn file(session:u64,turn:u64)->io::Result<PathBuf> {
    Ok(folder()?.join(format!("{session}-{turn}.bin")))
}

pub struct Proof {
    pub host:String,pub session:u64,pub turn:u64,pub dir:PathBuf,pub agent:String,pub tag:String,
}

impl Proof {
    fn header(&self)->Vec<u8> {
        let mut b=b"DLR1".to_vec();
        self.host.put(&mut b);
        self.session.put(&mut b);
        self.turn.put(&mut b);
        crate::projects::key(&self.dir).put(&mut b);
        self.agent.put(&mut b);
        self.tag.put(&mut b);
        b
    }

    pub fn save<'a>(&self,service:&str,events:impl Iterator<Item=&'a Data>)->io::Result<()> {
        let mut b=self.header();
        service.to_owned().put(&mut b);
        for d in events {
            // 不落盘审批控件、命令增量或补丁；保留判定本轮是否完整所需的工具状态。
            if matches!(d,Data::Begin(..)|Data::Archive(_)|Data::Event(Event::Ready{..}|Event::Tool(_)|Event::Text(_)|Event::FinalText(_)|Event::Denied(_)|Event::Done)) {
                d.put(&mut b);
            }
        }
        if b.len()>MAX_FRAME { return Err(io::ErrorKind::FileTooLarge.into()) }
        let bytes=protect(&b,true)?;
        let mut f=fs::File::create_new(file(self.session,self.turn)?)?;
        f.write_all(&bytes)?;
        f.sync_all()
    }

    pub fn load(&self,service:&str)->Option<Vec<Data>> {
        let path=file(self.session,self.turn).ok()?;
        if fs::metadata(&path).ok()?.len()>MAX_FRAME as u64+4096 { return None }
        let bytes=protect(&fs::read(path).ok()?,false).ok()?;
        let mut b=bytes.strip_prefix(self.header().as_slice())?;
        let id=String::get(&mut b)?;
        if !service.is_empty() && id!=service { return None }
        let mut data=vec![Data::Reset];
        while !b.is_empty() {
            let frame=Data::get(&mut b)?;
            if matches!(frame,Data::Event(Event::Done)) && !b.is_empty() { return None }
            data.push(frame);
        }
        if !matches!(data.get(1),Some(Data::Begin(..))) || !matches!(data.last(),Some(Data::Event(Event::Done))) { return None }
        Some(data)
    }
}
