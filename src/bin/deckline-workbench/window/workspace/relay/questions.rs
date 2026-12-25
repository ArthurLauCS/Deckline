//! 每次只挂起一个步骤。答疑只能回原发起人，确认后继续原步骤，模型不能填写路由。
use super::*;
pub(super) mod recovery;

#[derive(Default)]
pub(super) struct Round {
    resume:Option<Step>,
    owner_asked:Option<Step>,
    user_asked:Option<Step>,
    question:String,
}

impl Round {
    pub(super) fn park(&self)->String {
        let encode=|s:Option<Step>|s.map_or(0,recovery::number);
        format!("[{},{},{},{}]",encode(self.resume),encode(self.owner_asked),encode(self.user_asked),quote(&self.question))
    }
    pub(super) fn resume(v:&Json)->Option<Self> {
        let [resume,owner,user,q]=v.arr() else { return None };
        Some(Self { resume:recovery::step(resume.u64()),owner_asked:recovery::step(owner.u64()),user_asked:recovery::step(user.u64()),question:q.str()?.into() })
    }
}

const OWNER:&str="ASK_OWNER";
const USER:&str="ASK_USER";
const ANSWER:&str="ANSWER";

pub(super) struct Confirmation {
    write:u64,
    step:Step,
    draft:String,
}

impl Job {
    pub(super) fn resumable(&self)->Step { self.questions.resume.unwrap_or(self.step) }

    fn may_ask_owner(&self)->bool {
        self.step.role()!=0 && self.questions.owner_asked!=Some(self.step) && self.questions.user_asked!=Some(self.step)
    }

    pub(super) fn instructions(&self,text:&mut String) {
        let token=format!("{}-{}",self.id,self.log.len()+1);
        let (head,end)=crate::relay_text::rules();
        text.push_str(head);
        if crate::language::is_en() {
            if self.step==Step::Clarify {
                text.push_str(&format!("When you have a clear basis, write only ANSWER {token} on the first line and nothing but the technical answer from the next line on. "));
            } else {
                text.push_str("If you can finish, deliver what this step asks for and do not repeat the markers below. ");
                if self.may_ask_owner() {
                    text.push_str(&format!("If the original owner must explain an existing technical fact, write only ASK_OWNER {token} on the first line and one specific question on the next. "));
                }
            }
            if self.questions.user_asked!=Some(self.resumable()) {
                text.push_str(&format!("If necessary information is missing, or the user has to decide the scope, a preference or permissions, write only ASK_USER {token} on the first line and, on the next, one question the user should answer. Do not decide for the user. "));
            } else {
                text.push_str("The user has already answered for this step, so continue the original task with it. If something is still unclear, list what is unfinished and do not ask again. ");
            }
            text.push_str(end);
            return
        }
        if self.step==Step::Clarify {
            text.push_str(&format!("有明确依据时首行单独写 ANSWER {token}，下一行只给出技术答复。"));
        } else {
            text.push_str("可以完成时直接按本步要求交付，不要重复下面的标记。");
            if self.may_ask_owner() {
                text.push_str(&format!("若必须请原发起人解释已有技术事实，首行单独写 ASK_OWNER {token}，下一行只写一个具体问题。"));
            }
        }
        if self.questions.user_asked!=Some(self.resumable()) {
            text.push_str(&format!("若缺少必要信息，或需要用户决定范围、偏好及权限，首行单独写 ASK_USER {token}，下一行写清需要用户回答的一个问题。不能代替用户决定。"));
        } else {
            text.push_str("本步已得到用户补充，请据此继续原任务。仍有疑点请列明未完成项，不再发起提问。");
        }
        text.push_str(end);
    }

    fn stop_question(&mut self,reason:&'static str)->Option<bool> {
        self.failure=Some(reason);
        self.end(reason);
        Some(false)
    }

    fn wait_for_user(&mut self,question:String)->Option<bool> {
        let resume=self.resumable();
        if self.questions.user_asked==Some(resume) {
            return self.stop_question("本步已经问过用户，仍有疑问，请人工核对")
        }
        self.questions.user_asked=Some(resume);
        self.questions.question=question;
        self.state=State::Waiting(next_key());
        *self.log.last_mut().unwrap()=format!("{} · {} · 等你回答",self.step.title(),self.current().agent);
        Some(true)
    }

    pub(super) fn handle_question(&mut self,reply:&str)->Option<bool> {
        let (line,body)=reply.trim().split_once('\n').unwrap_or((reply.trim(),""));
        let mut words=line.split_whitespace();
        let command=words.next().unwrap_or("");
        let token=format!("{}-{}",self.id,self.log.len());
        let body=body.trim();
        if !matches!(command,OWNER|USER|ANSWER) {
            if self.step==Step::Clarify {
                return self.wait_for_user(format!("{}\n{}",crate::language::tr("发起人未给出可确认的技术答复，请你确认。","The owner gave no technical answer that could be confirmed. Please confirm."),self.questions.question))
            }
            return None
        }
        if words.next()!=Some(&token) || words.next().is_some() || body.is_empty() {
            return self.stop_question("提问编号或内容不完整，未转发，请核对本轮")
        }
        if body.chars().count()>2000 {
            return self.stop_question("接力提问或答疑过长，未截断转发，请人工核对")
        }
        match command {
            OWNER if self.may_ask_owner()=>{
                let agent=self.current().agent;
                self.questions.resume=Some(self.step);
                self.questions.owner_asked=Some(self.step);
                self.questions.question=body.into();
                self.answers.push((if crate::language::is_en() { format!("{agent} · question from {}",self.step.display_title()) } else { format!("{agent} · {}提问",self.step.title()) },body.into()));
                *self.log.last_mut().unwrap()=format!("{} · {agent} · 请发起人答疑",self.step.title());
                self.step=Step::Clarify;
                self.state=State::Ready;
                Some(true)
            }
            USER=>self.wait_for_user(body.into()),
            ANSWER if self.step==Step::Clarify=>{
                let agent=self.current().agent;
                self.answers.push((format!("{agent} · {}",crate::relay_text::clarified()),body.into()));
                *self.log.last_mut().unwrap()=format!("答疑 · {agent} · 已答复，返回原步骤");
                self.resume();
                Some(true)
            }
            _=>self.stop_question("这一步不能继续自动追问，已停止接力，请核对")
        }
    }

    fn resume(&mut self) {
        if let Some(step)=self.questions.resume.take() { self.step=step; }
        self.questions.question.clear();
        self.state=State::Ready;
        self.warned=false;
    }

    pub(super) fn pending_text(&self)->(String,String) {
        let recipient=self.people[self.resumable().role()];
        (if crate::language::is_en() {
            format!("Task {} · {}\n{} asked. {} continues after your answer: {}",self.id,self.subject(),self.current().seat(),recipient.seat(),self.resumable().display_title())
        } else { format!("任务 {} · {}\n{} 提问，答复后由 {} 继续{}",self.id,self.subject(),self.current().seat(),recipient.seat(),self.resumable().title()) },
            self.questions.question.clone())
    }

    fn decide(&mut self,addr:Address,key:u64,value:&str)->Check<()> {
        if self.state!=State::Waiting(key) || addr!=self.current() { return Err(crate::language::tr("问题已变化，回答未提交","Question changed. Answer not submitted.")) }
        if value.trim().is_empty() { return Err(crate::language::tr("请填写回答","Enter an answer")) }
        if value.chars().count()>2000 || value.contains('\0') { return Err(crate::language::tr("请把回答控制在 2000 字以内","Keep the answer under 2000 characters")) }
        use crate::language::tr;
        let answer=format!("{}{}\n{}{}",tr("问题：","Question: "),self.questions.question,tr("用户回答：","User's answer: "),value.trim());
        self.answers.push((crate::relay_text::answered().into(),answer));
        let resume=self.resumable();
        let addr=self.people[resume.role()];
        let old=std::mem::replace(&mut self.step,resume);
        let text=self.message(false);
        self.step=old;
        if too_long(addr,&text) {
            self.answers.pop();
            return Err(crate::language::tr("合并后内容过长，请缩短回答或取消本次接力","Combined text is too long. Shorten the answer or cancel the relay."))
        }
        *self.log.last_mut().unwrap()=format!("{} · {} · 用户已回答",self.step.title(),self.current().agent);
        self.confirming=Some(Confirmation { write:restore::next_write(),step:self.step,draft:value.into() });
        self.step=resume;
        self.state=State::Ready;
        Ok(())
    }
}

// 旧现场可能仍显示“等你回答”。先让它失效，再发给原会话，避免两个窗口重复接力。
pub(super) fn confirmed(job:&Shared)->Check<bool> {
    let Some(write)=job.borrow().confirming.as_ref().map(|p|p.write) else { return Ok(true) };
    match restore::answer_saved(write) {
        Ok(false)=>return Ok(false),
        Ok(true)=>{
            let mut j=job.borrow_mut();
            j.confirming=None;
            j.resume();
            return Ok(true)
        }
        Err(_)=>{}
    }
    let (addr,key,title,question,draft)={
        let mut j=job.borrow_mut();
        let saved=j.confirming.take().unwrap();
        j.step=saved.step;
        j.answers.pop();
        let addr=j.current();
        let key=next_key();
        j.state=State::Waiting(key);
        let (title,question)=j.pending_text();
        *j.log.last_mut().unwrap()=format!("{} · {} · 未保存，等你回答",j.step.title(),addr.agent);
        (addr,key,title,question,saved.draft)
    };
    let reason=crate::language::tr("确认状态未保存，回答未发送，请检查其他窗口或磁盘","State not saved, answer not sent. Check other windows or the disk.");
    with_app(addr.pane,|a|{
        let n=addr.locate(a).ok_or(crate::language::tr("原提问会话已变化，未发送","The asking chat changed. Not sent."))?;
        let c=a.slot_mut(n);
        c.tasks.ask_relay(key,format!("{} · {title}",crate::language::tr("未发出","Not sent")),question.clone());
        c.tasks.restore_relay_draft(&draft);
        c.status=reason.into();
        record(addr.pane,c,Change::Request(key,chat::waiting(false)),&question);
        Ok(())
    }).ok_or(crate::language::tr("原提问会话已关闭，未发送","The asking chat was closed. Not sent."))??;
    sidebar::error(reason);
    repaint(job);
    Ok(false)
}

impl App {
    pub(in crate::window) fn decide_relay(&mut self,key:u64,answer:Option<&str>)->Check<()> {
        let addr=Address::at(self,&self.chat);
        let job=self.chat.relay.job.clone().ok_or(crate::language::tr("接力已结束","Relay has ended"))?;
        if self.chat.tasks.current_key()!=Some(key) || job.borrow().state!=State::Waiting(key) || job.borrow().current()!=addr || self.chat.tasks.relay_edit() {
            return Err(crate::language::tr("问题已变化，请重新查看","Question changed. Review it again."))
        }
        if let Some(value)=answer {
            arm(job.borrow().people[0].pane)?;
            job.borrow_mut().decide(addr,key,value)?;
        }
        else { job.borrow_mut().end("用户取消了接力，未提交回答"); }
        clear(self,addr);
        repaint(&job);
        Ok(())
    }
}

pub(super) fn clear(a:&mut App,addr:Address) {
    let Some(n)=addr.locate(a) else { return };
    let active=a.slot(n).active;
    let c=a.slot_mut(n);
    c.tasks.finish();
    c.status=if c.relay.live() { crate::language::tr("回答已确认，等待继续接力","Answer confirmed. Waiting for the relay.") } else { crate::language::tr("接力已取消","Relay cancelled") }.into();
    record(addr.pane,c,Change::Resolved,&c.status);
    if active {
        a.answer.clear();
        a.info.clear();
    }
}

pub(super) fn cancel(job:&Shared)->Check<()> {
    let (state,addr)={ let j=job.borrow(); (j.state,j.current()) };
    if state==State::Partial { sidebar::seen(job.borrow().people[0].key); }
    if state==State::Writing { return Err(crate::language::tr("正在写入已确认的修改，可先暂停后续步骤","Writing the confirmed edit. Pause later steps first.")) }
    if let State::Waiting(key)=state {
        with_app(addr.pane,|a|{
            let n=addr.locate(a).ok_or(crate::language::tr("提问会话已变化","The asking chat changed"))?;
            if !a.slot(n).tasks.items().any(|(k,_,_)|k==key) { return Err(crate::language::tr("问题已变化，请重新查看","Question changed. Review it again.")) }
            job.borrow_mut().end("已取消后续步骤，未提交本次请求");
            clear(a,addr);
            Ok(())
        }).ok_or(crate::language::tr("接力会话正在切换，请重试","The relay chat is switching. Try again."))??;
    } else { job.borrow_mut().end("已取消后续接力，当前操作仍可完成"); }
    repaint(job);
    Ok(())
}
