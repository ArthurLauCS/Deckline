use super::*;

const ROW:f32=29.;

#[derive(PartialEq,Eq)]
pub(in crate::window) struct Stamp {
    id:String,
    owner:u64,
    state:State,
    paused:bool,
    requests:[Option<(u64,&'static str)>;3],
}

impl Job {
    fn stamp(&self)->Stamp {
        Stamp { id:self.id.clone(),owner:self.people[0].key,state:self.state,paused:!self.awake(),requests:self.pending }
    }

    fn reply_at(&self,i:usize)->Option<&str> {
        if let Some(pair)=&self.parallel && let Branch::Done(text)=&pair[i-1] && !text.is_empty() { return Some(text) }
        if self.parallel.is_some() {
            let label=parallel::source_label(self.people[i],i-1);
            return self.answers.iter().find(|(seat,_)|*seat==label).map(|(_,s)|s.as_str())
        }
        self.answers.get(i-usize::from(self.ordered || self.followup)).map(|(_,s)|s.as_str())
    }

    fn running(&self,i:usize)->bool {
        self.request_at(i).is_none() && (matches!(self.branch(self.people[i].key),Some(Branch::Pending {..}))
            || self.step.role()==i && matches!(self.state,State::Sent|State::Received))
    }

    pub(super) fn card_running(&self)->bool {
        self.direct && (1..self.people.len()).any(|i|self.running(i))
    }
}

impl App {
    fn card(&self)->Option<Shared> {
        let job=self.chat.relay.job.as_ref()?;
        let j=job.borrow();
        if !j.direct || j.people[0].key!=self.chat.key || self.chat.relay.title.is_empty() ||
            j.state==State::Ended && !j.ordered { return None }
        Some(job.clone())
    }

    pub(in crate::window) fn card_height(&self)->f32 {
        self.card().map_or(0.,|job|ROW*job.borrow().people.len() as f32+6.)
    }

    pub(in crate::window) fn draw_card(&self,p:&Paint,w:f32,bottom:f32) {
        let Some(job)=self.card() else { self.card_stamp.take(); return };
        let j=job.borrow();
        self.card_stamp.set(Some(j.stamp()));
        let height=ROW*j.people.len() as f32+6.;
        let y=bottom-height;
        p.fill(0.,y,w,height,PAL.panel);
        p.fill(0.,y,w,1.,PAL.line);
        let done=j.state==State::Ended;
        let title=if done {
            if j.delivered { "协作已完成" } else { "协作已停止" }
        } else if !j.awake() { "已暂停后续步骤" } else if j.state==State::Partial { "待选择回传内容" }
            else if j.step==Step::Report { "正在汇总" } else { "协作进度" };
        p.label(16.,y+7.,w-184.,if done {title} else {j.renewal.as_deref().unwrap_or(title)},&p.fonts.bold,PAL.text);
        if !done {
            p.round(w-166.,y+4.,70.,24.,5.,PAL.surface);
            p.paragraph(rect(w-166.,y+4.,70.,24.),if j.state==State::Partial { "选择" } else if j.awake() { "暂停" } else { "继续" },&p.fonts.caption,PAL.text);
        }
        p.round(w-90.,y+4.,78.,24.,5.,PAL.surface);
        p.paragraph(rect(w-90.,y+4.,78.,24.),if done { "收起" } else { "取消后续" },&p.fonts.caption,PAL.muted);
        for (i,addr) in j.people.iter().enumerate().skip(1) {
            let top=y+ROW*i as f32;
            let (state,action,tone)=if let Some((_,label))=j.request_at(i) { (label,"去处理 ›",PAL.accent) }
                else if j.reply_at(i).is_some_and(|s|s.len()>chat::MAX_HANDOFF) { ("超过 64 KB","看原文 ›",PAL.accent) }
                else if j.reply_at(i).is_some() { ("已回复 ✓","看原文 ›",PAL.pos) }
                else if matches!(j.branch(addr.key),Some(Branch::Failed(_))) || done { ("未交付","",PAL.neg) }
                else if j.running(i) {
                    let tone=if motion::enabled() { blend(PAL.track,PAL.link,0.72+0.28*(j.since.elapsed().as_secs_f32()*2.6).sin()) } else { PAL.link };
                    ("运行中","",tone)
                } else { ("等待中","",PAL.muted) };
            p.round(17.,top+12.,6.,6.,3.,tone);
            p.label(32.,top+6.,(w-258.).min(210.),&addr.seat(),&p.fonts.body,PAL.text);
            p.label((w-220.).min(248.),top+6.,126.,state,&p.fonts.small,tone);
            p.label(w-91.,top+6.,85.,action,&p.fonts.small,PAL.link);
        }
    }

    pub(in crate::window) fn click_card(&mut self,w:f32,bottom:f32,x:f32,y:f32) {
        let Some(job)=self.card() else { return };
        let j=job.borrow();
        let stamp=self.card_stamp.take();
        if stamp!=Some(j.stamp()) { self.info="进度已变化，请核对后再点".into(); return }
        self.card_stamp.set(stamp);
        let i=((y-bottom+6.+ROW*j.people.len() as f32)/ROW) as usize;
        if i>=j.people.len() { return }
        let visit=|key:u64|unsafe { let _=PostMessageW(Some(self.hwnd),RELAY_MENU,WPARAM(self.chat.key as usize),LPARAM(key as isize)); };
        if i>0 {
            if let Some((key,_))=j.request_at(i) { visit(key); }
            else if let Some(reply)=j.reply_at(i) { self.reader.show_reply(&j.people[i].seat(),reply); }
        } else if x>=w-170. {
            let cancel=x>=w-90.;
            if j.state==State::Ended {
                if cancel { self.chat.relay.manual(); }
                return
            }
            if !cancel && j.state==State::Partial { visit(0); return }
            let (state,pause)=(j.state,(!cancel).then(||j.awake()));
            drop(j);
            if let Err(e)=menu::control(&job,state,pause) { self.info=e.into(); }
        }
    }
}
