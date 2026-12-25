//! 开发接力。执行者只提交文字建议，工作台逐次确认并回读文件，再交给独立会话复核。
use super::*;
use crate::history::Kind;
mod file;
#[cfg(test)]
mod tests;

pub(super) struct Development {
    pub target:file::Target,
    pub pending:Option<file::Edit>,
    writes:usize,
    revised:bool,
    incomplete:Option<&'static str>,
    writing:Option<std::thread::JoinHandle<Check<file::Target>>>,
}

impl Drop for Development {
    fn drop(&mut self) {
        // 关窗时等待已确认的替换完成，避免进程退出中断写入。
        if let Some(write)=self.writing.take() { let _=write.join(); }
    }
}

impl Development {
    pub fn select(root:&Path,path:PathBuf)->Check<Self> {
        Ok(Self { target:file::Target::select(root,path)?,pending:None,writes:0,revised:false,incomplete:None,writing:None })
    }

    // 仅驻留同一后台。接回时重新核对文件身份和原文，重新生成审批，绝不恢复写线程。
    pub(super) fn park(&self)->String {
        let edit=self.pending.as_ref().map_or("null".into(),|e|quote(&format!("EDIT resume\n<<<\n{}\n===\n{}\n>>>",e.old,e.new)));
        format!("[{},{},{},{},{}]",self.target.checkpoint(),self.writes,self.revised,self.incomplete.is_some(),edit)
    }
    pub(super) fn resume(root:&Path,v:&Json)->Option<Self> {
        let [target,count,revised,incomplete,edit]=v.arr() else { return None };
        let [path,canonical,before]=target.arr() else { return None };
        let mut d=Self::select(root,path.str()?.into()).ok()?;
        if !d.target.same(Path::new(canonical.str()?),before.str()?) { return None }
        d.writes=count.u64() as usize;
        d.revised=revised.bool();
        if incomplete.bool() { d.incomplete=Some(crate::language::tr("复核未完成，请核对文件","Review incomplete. Check the file.")); }
        if let Some(raw)=edit.str() { d.pending=Some(d.target.parse(raw,"resume").ok()?); }
        Some(d)
    }

    pub fn message(&self,j:&Job,display:bool)->String {
        let name=self.target.name();
        let step=j.step.display_title();
        let token=format!("{}-{}",j.id,j.log.len()+1);
        let (open,scope)=crate::relay_text::editing();
        let written=crate::language::tr("已确认写入 {} 次","Confirmed writes so far: {}").replace("{}",&self.writes.to_string());
        let mut text=format!("{step} · {}{open}{}{scope}{name}\n{written}",j.question,j.id);
        for (label,answer) in &j.answers { text.push_str(&format!("\n\n〔{label}〕\n{answer}")); }
        if display { return text }
        text.push_str(crate::relay_text::development());
        if crate::language::is_en() {
            match j.step {
                Step::Plan=>text.push_str("You are the owner. Give a short analysis of the request, the acceptance criteria and a checklist, then wait for the workbench to arrange the work."),
                Step::Work|Step::Revise=>{
                    if j.step==Step::Revise { text.push_str("Fix once more, only the problems the independent review raised, on top of the file as it is now."); }
                    text.push_str(&format!("\nYou are the worker. Read {name} first. The workbench shows the diff, the user confirms it, and the workbench does the writing. Propose exactly one replacement of consecutive whole lines, choose the smallest original text that matches only once, and keep the indentation. Output only the format below, with no code fence, explanation or ellipsis. If it cannot be changed, say why.\nEDIT {token}\n<<<\nthe original whole lines\n===\nthe replacement whole lines\n>>>"));
                }
                Step::Review=>text.push_str(&format!("You are the independent reviewer. Read {name} again and compare the diff the workbench read back with the actual file and the acceptance criteria. Read the target file only and do no unrelated probing. Write only PASS or RECHECK on the first line, then the basis, what was not tested and the problems to fix on the next.")),
                Step::Report=>text.push_str("You are the original owner. Report to the user what was actually written, the conclusion of the independent review, the evidence and what was not tested. If the review did not pass, say so clearly."),
                Step::Clarify=>text.push_str("You are the owner. Answer only with existing technical facts and do not decide for the user."),
            }
            j.instructions(&mut text);
            return text
        }
        match j.step {
            Step::Plan=>text.push_str("你是发起人，给出简短需求分析、验收标准和检查清单，等待本工作台安排执行。"),
            Step::Work|Step::Revise=>{
                if j.step==Step::Revise { text.push_str("仅针对独立复核提出的问题，基于已写入的当前文件再修一次。"); }
                text.push_str(&format!("\n你是执行者，先读取 {name}。工作台展示差异，由用户确认，工作台负责写入。只提一处连续整行替换，选择能唯一匹配的最小原文，保留缩进。只输出如下格式，禁止代码围栏、解释及省略号。若不能改请说明原因。\nEDIT {token}\n<<<\n原文整行\n===\n替换后的整行\n>>>"));
            }
            Step::Review=>text.push_str(&format!("你是独立复核者，重新读取 {name}，用工作台回读的差异对照实际文件和验收标准。只需读取目标文件，不做无关探测。首行只写 PASS 或 RECHECK，下一行写依据、未测项及需要修正的问题。")),
            Step::Report=>{
                text.push_str("你是原发起人，向用户汇总实际写入、独立复核结论、证据和未测试项目。复核未通过时明确说未通过。");
            }
            Step::Clarify=>text.push_str("你是发起人，只答复已有技术事实，不代替用户做决定。"),
        }
        j.instructions(&mut text);
        text
    }

    pub fn preview(&self,j:&Job)->History {
        use crate::language::{is_en,tr};
        let edit=self.pending.as_ref().unwrap();
        let mut h=History::default();
        h.line(Kind::Heading,&format!("{} {}",j.current().seat(),tr("提议修改 · 等你确认","proposes an edit · waiting for you")));
        h.line(Kind::Label,&format!("{} {} · {}",tr("任务","Task"),j.id,j.subject()));
        let [a,b,c]=[0,1,2].map(|i|j.people[i].seat());
        h.line(Kind::Text,&if is_en() { format!("{a} starts → {b} works → {c} reviews") } else { format!("{a} 发起 → {b} 执行 → {c} 复核") });
        h.line(Kind::Code,&self.target.path.display().to_string());
        h.line(Kind::Label,&tr("第 {} 行起 · 仅替换下列内容，拒绝会结束接力","From line {} · Only the lines below are replaced. Declining ends the relay").replace("{}",&edit.line.to_string()));
        for (kind,sign,block) in [(Kind::Remove,"−",&edit.old),(Kind::Add,"+",&edit.new)] {
            for line in block.split('\n') { h.line(kind,&format!("{sign}  {line}")); }
        }
        h.line(Kind::Label,tr("仅本次修改生效。修改前后内容会随任务交给复核者和发起人。","Applies to this edit only. The reviewer and the owner get the text before and after with the task."));
        h
    }
}

impl Job {
    pub(super) fn subject(&self)->String {
        self.question.trim().lines().next().unwrap_or("").chars().take(90).collect()
    }

    pub(super) fn wait_label(&self)->&'static str {
        chat::waiting(self.development.as_ref().is_some_and(|d|d.pending.is_some()))
    }

    pub(super) fn incomplete_review(&mut self,reason:&'static str)->bool {
        let dev=self.development.as_mut().unwrap();
        dev.incomplete=Some(reason);
        *self.log.last_mut().unwrap()=reason.into();
        use crate::language::tr;
        self.answers.push((tr("工作台 · 复核未完成","Workbench · review incomplete").into(),
            format!("{}{}",shown(reason),tr("。只汇报已写入的内容和未完成项，提醒用户查看复核会话。不能宣称通过。",". Report only what was written and what is unfinished, and remind the user to look at the reviewer's chat. Do not claim it passed."))));
        self.step=Step::Report;
        self.state=State::Ready;
        self.warned=false;
        true
    }

    pub(super) fn development_reply(&mut self,reply:&str)->Option<bool> {
        let actor=self.current().seat();
        let dev=self.development.as_mut()?;
        let result=match self.step {
            Step::Work|Step::Revise=>{
                let token=format!("{}-{}",self.id,self.log.len());
                dev.target.parse(reply,&token).map(|edit|{
                    dev.pending=Some(edit);
                    self.state=State::Waiting(next_key());
                    *self.log.last_mut().unwrap()=format!("{} · {actor} · 等你审批",self.step.title());
                })
            }
            Step::Review=>{
                let (verdict,body)=reply.trim().split_once('\n').unwrap_or(("",""));
                let verdict=verdict.trim();
                if !matches!(verdict,"PASS"|"RECHECK") || body.trim().is_empty() {
                    return Some(self.incomplete_review("文件已改，复核缺少明确结论或依据"))
                } else {
                    dev.target.verify().map(|_|{
                        let retry=verdict=="RECHECK" && !dev.revised;
                        if !retry && verdict=="RECHECK" { dev.incomplete=Some("文件已改，返工后复核仍未通过"); }
                        let status=if retry { "退回原执行者" } else if verdict=="PASS" { "通过" } else { "仍未通过，请人工核对" };
                        *self.log.last_mut().unwrap()=format!("复核 · {actor} · {status}");
                        self.answers.push((format!("{actor} {} · {}",crate::language::tr("独立复核","independent review"),menu::state_text(status)),reply.into()));
                        self.step=if retry { dev.revised=true; Step::Revise } else { Step::Report };
                        self.state=State::Ready;
                    })
                }
            }
            Step::Report if dev.target.verify().is_err()=>Err("汇总期间文件已变化，原复核结论已过期，请重新核对"),
            Step::Report if dev.incomplete.is_some()=>Err(dev.incomplete.unwrap()),
            _=>return None,
        };
        if let Err(reason)=result {
            self.failure=Some(reason);
            self.end(reason);
            return Some(false)
        }
        Some(true)
    }

    fn apply_edit(&mut self)->Check<()> {
        if !self.awake() { return Err("接力已暂停，请先继续接力，再确认修改") }
        let actor=self.current().seat();
        let dev=self.development.as_mut().ok_or("修改已失效")?;
        let edit=dev.pending.take().ok_or("修改已处理")?;
        use crate::language::{is_en,tr};
        let (name,line,before,after)=(dev.target.name(),edit.line,&edit.old,&edit.new);
        let receipt=if is_en() { format!("{name} from line {line}\nBefore\n{before}\nAfter\n{after}") } else { format!("{name} 第 {line} 行起\n原文\n{before}\n写入后\n{after}") };
        let mut target=dev.target.clone();
        self.answers.push((format!("{} · {actor}",tr("工作台 · 已确认并回读","Workbench · confirmed and read back")),receipt));
        let old=std::mem::replace(&mut self.step,Step::Review);
        let fits=!too_long(self.current(),&self.message(false));
        self.step=old;
        if !fits { return Err("修改回执过长，复核会话无法接收，本次未写入") }
        let write=std::thread::Builder::new().spawn(move ||{
            target.apply(edit)?;
            Ok(target)
        }).map_err(|_|"无法开始写入，文件未修改")?;
        self.development.as_mut().unwrap().writing=Some(write);
        self.state=State::Writing;
        *self.log.last_mut().unwrap()=format!("{} · {actor} · 已确认，正在写入",self.step.title());
        Ok(())
    }

    fn poll_write(&mut self)->Check<()> {
        let actor=self.current().seat();
        let dev=self.development.as_mut().ok_or("未找到修改记录")?;
        if dev.writing.as_ref().is_some_and(|w|!w.is_finished()) { return Ok(()) }
        dev.target=dev.writing.take().ok_or("未找到写入记录")?.join().map_err(|_|"写入中断，请核对目标文件")??;
        dev.writes+=1;
        *self.log.last_mut().unwrap()=format!("{} · {actor} · 已写入并回读 · 第 {} 次",self.step.title(),dev.writes);
        self.step=Step::Review;
        self.state=State::Ready;
        Ok(())
    }
}

impl App {
    pub(in crate::window) fn decide_edit(&mut self,key:u64,accept:bool)->Check<()> {
        let addr=Address::at(self,&self.chat);
        let job=self.chat.relay.job.clone().ok_or(shown("修改已失效"))?;
        {
            let j=job.borrow();
            if self.chat.tasks.current_key()!=Some(key) || !self.chat.tasks.relay_edit() ||
                j.state!=State::Waiting(key) || j.current()!=addr { return Err(crate::language::tr("修改已变化，请重新核对","The edit changed. Check it again.")) }
            if accept {
                if !j.awake() { return Err(shown("接力已暂停，请先继续接力，再确认修改")) }
                arm(j.people[0].pane)?;
            }
        }
        let result=if accept { job.borrow_mut().apply_edit() } else {
            job.borrow_mut().end("已拒绝本次修改，后续已取消，之前已写入的内容保留");
            Ok(())
        };
        questions::clear(self,addr);
        if let Err(reason)=result {
            failed(&job,reason);
            let reason=shown(reason);
            self.chat.status=reason.into();
            self.chat.outcome=Some(Change::Failed);
            record(self.hwnd,&self.chat,Change::Failed,reason);
            return Err(reason)
        }
        use crate::language::tr;
        self.chat.status=if accept { tr("正在写入并回读","Writing and reading back") } else { tr("已拒绝，本次未写入","Declined. Nothing written") }.into();
        repaint(&job);
        Ok(())
    }
}

pub(super) fn poll(job:&Shared) {
    let addr=job.borrow().current();
    let result=job.borrow_mut().poll_write();
    if job.borrow().state==State::Writing && result.is_ok() { return }
    if let Err(reason)=result { failed(job,reason); }
    with_app(addr.pane,|a|{
        let Some(n)=addr.locate(a) else { return };
        let c=a.slot_mut(n);
        if let Err(reason)=result {
            let reason=shown(reason);
            c.status=reason.into();
            c.outcome=Some(Change::Failed);
            record(addr.pane,c,Change::Failed,reason);
        } else {
            c.status=crate::language::tr("已写入并回读，等待独立复核","Written and read back. Waiting for the independent review").into();
            record(addr.pane,c,Change::Session("已写入"),&c.status);
        }
    });
    repaint(job);
}
