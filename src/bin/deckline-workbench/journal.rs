//! 每轮的最近增量和可按原顺序重建现场的快照。历史文本合并，审批和结果保留顺序。
use crate::{codex::{Event,Request,RequestKey,RequestKind,Reply},wire::*};
use std::{collections::{HashMap,HashSet,VecDeque},sync::Arc,time::{Duration,Instant}};

pub type Frame=Arc<Vec<u8>>;
pub fn packet(instance:&str,session_id:u64,turn_id:u64,seq:u64,data:Data)->Frame {
    Arc::new(Packet { instance:instance.into(),session_id,turn_id,seq,data }.encode())
}

#[derive(Default)]
pub struct Journal {
    pub turn:u64,pub seq:u64,pub running:bool,pub stopping:bool,pub terminal:Option<u64>,
    pub tools:HashSet<String>,pub children:HashSet<String>,
    pending:HashMap<u64,(Request,Instant)>,
    snapshot:Vec<(u64,Data)>,recent:VecDeque<(u64,Frame)>,recent_size:usize,bytes:usize,
}
impl Journal {
    pub fn busy(&self)->bool {
        self.running || self.stopping || self.terminal.is_some() || !self.pending.is_empty() || !self.tools.is_empty() || !self.children.is_empty()
    }
    pub fn expired(&self)->bool { self.pending.values().any(|(_,d)|Instant::now()>=*d) }
    pub fn decide(&mut self,key:&RequestKey,reply:&Reply)->bool {
        let Some((request,deadline))=self.pending.get(&key.id) else { return false };
        if self.stopping || !self.running || !request.matches(key) || Instant::now()>=*deadline { return false }
        let valid=match (&request.kind,reply) {
            (RequestKind::Approval {once:true,..},Reply::Accept)=>true,
            (RequestKind::Approval {..}|RequestKind::Permissions,Reply::Decline)=>true,
            (RequestKind::Ask {questions,..},Reply::Answer(a))=>a.len()==questions.len() && questions.iter().zip(a).all(|(q,value)|
                !value.trim().is_empty() && (q.custom || q.options.iter().any(|(label,_)|label==value))),
            _=>false,
        };
        if valid { self.pending.remove(&key.id); }
        valid
    }
    pub fn ack(&mut self,seq:u64) {
        if self.terminal==Some(seq) {
            self.terminal=None;
            // 下一轮会新建 Journal，空闲页签无需保留本轮的大块容量。
            self.snapshot=Vec::new();
            self.recent=VecDeque::new();
            self.recent_size=0;
            self.bytes=0;
        }
    }
    pub fn full(&self)->bool { self.bytes>=MAX_FRAME || self.snapshot.len()>=65536 }
    pub fn push(&mut self,instance:&str,id:u64,data:Data)->Frame {
        self.seq+=1;
        match &data {
            Data::Event(Event::Request(r,_))=>{ self.pending.insert(r.id,(r.clone(),Instant::now()+Duration::from_secs(3600))); }
            Data::Event(Event::Resolved(k))=>{ self.pending.remove(&k.id); }
            Data::Stopping=>{ self.stopping=true; self.pending.clear(); }
            Data::Event(Event::Tool(op))=>{
                use crate::operation::State;
                if op.state==State::Running { self.tools.insert(op.id.clone()); } else { self.tools.remove(&op.id); }
                if let Some(agent)=&op.agent {
                    for (child,state,_) in &agent.workers {
                        if matches!(state,State::Running|State::Unknown) { self.children.insert(child.clone()); } else { self.children.remove(child); }
                    }
                }
            }
            Data::Event(Event::Done|Event::Failed(_)|Event::Stopped|Event::Closed(_)) if self.running=>{
                self.running=false;
                self.stopping=false;
                self.terminal=Some(self.seq);
                self.pending.clear();
            }
            _=>{}
        }
        let p=Packet {instance:instance.into(),session_id:id,turn_id:self.turn,seq:self.seq,data};
        let bytes=Arc::new(p.encode());
        self.bytes+=bytes.len();
        self.recent_size+=bytes.len();
        self.recent.push_back((self.seq,bytes.clone()));
        while self.recent.len()>256 || self.recent_size>8*1024*1024 {
            self.recent_size-=self.recent.pop_front().unwrap().1.len();
        }
        // 快照与增量使用同一组序号，重放时无需猜测合并前跨过了多少帧。
        self.snapshot.push((self.seq,p.data));
        bytes
    }
    pub fn seal(&self,proof:&crate::receipt::Proof,service:&str) {
        if !self.stopping && self.pending.is_empty() && matches!(self.snapshot.last(),Some((_,Data::Event(Event::Done)))) {
            let _=proof.save(service,self.snapshot.iter().map(|(_,d)|d));
        }
    }
    pub fn replay(&self,instance:&str,id:u64,last:u64,mut send:impl FnMut(Frame)) {
        if last>0 && last<=self.seq && (last==self.seq || self.recent.front().is_some_and(|(n,_)|*n<=last+1)) {
            for (_,p) in self.recent.iter().filter(|(n,_)|*n>last) { send(p.clone()); }
            return
        }
        send(packet(instance,id,self.turn,0,Data::Reset));
        for (seq,data) in &self.snapshot {
            // 已撤销或已决定的按钮不会重新出现在重开的窗口。
            if let Data::Event(Event::Request(r,_))=data && !self.pending.contains_key(&r.id) { continue }
            let mut b=Vec::new();
            instance.to_owned().put(&mut b);
            id.put(&mut b);
            self.turn.put(&mut b);
            seq.put(&mut b);
            data.put(&mut b);
            send(Arc::new(b));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deep_ack_releases_large_replay_allocations_only_for_the_matching_sequence() {
        let mut j=Journal {running:true,turn:10,..Default::default()};
        for _ in 0..4096 { j.push("h",1,Data::Event(Event::Text("a".into()))); }
        j.push("h",1,Data::Event(Event::Done));
        j.ack(j.seq-1);
        assert!(j.busy() && j.snapshot.len()==4097);
        j.ack(j.seq);
        assert!(!j.busy());
        assert_eq!(j.snapshot.capacity(),0);
        assert_eq!(j.recent.capacity(),0);
        assert_eq!((j.turn,j.seq),(10,4097));
    }

    #[test]
    fn expired_and_withdrawn_requests_reject_old_choices() {
        let mut j=Journal {running:true,turn:4,..Default::default()};
        let r=Request::local_approval("old","tool",false);
        let k=r.key();
        j.push("host",2,Data::Event(Event::Request(r,Default::default())));
        j.pending.get_mut(&k.id).unwrap().1=Instant::now();
        assert!(j.expired());
        assert!(!j.decide(&k,&Reply::Accept));
        j.push("host",2,Data::Event(Event::Resolved(k.clone())));
        assert!(!j.decide(&k,&Reply::Decline));
        j.replay("host",2,0,|p|assert!(!matches!(Packet::decode(&p).unwrap().data,Data::Event(Event::Request(..)))));
    }

    #[test]
    fn replay_survives_eviction_and_accepts_only_one_live_decision() {
        let mut j=Journal {running:true,turn:7,..Default::default()};
        let request=Request::local_approval("x","i",true);
        let key=request.key();
        j.push("h",4,Data::Event(Event::Request(request,Default::default())));
        for _ in 0..500 { j.push("h",4,Data::Event(Event::Text("字".into()))); }
        let mut full=String::new();
        let mut requests=0;
        j.replay("h",4,1,|f|match Packet::decode(&f).unwrap().data {
            Data::Event(Event::Request(..))=>requests+=1,Data::Event(Event::Text(d))=>full+=&d,_=>{}
        });
        assert_eq!((requests,full),(1,"字".repeat(500)));
        let mut tail=Vec::new();
        j.replay("h",4,499,|f|tail.push(Packet::decode(&f).unwrap().seq));
        assert_eq!(tail,[500,501]);
        assert!(j.decide(&key,&Reply::Accept));
        assert!(!j.decide(&key,&Reply::Accept));
        j.push("h",4,Data::Event(Event::Done));
        j.ack(501);
        assert!(j.busy());
        j.ack(502);
        assert!(!j.busy());
    }
}
