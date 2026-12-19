//! 只记工作台实际发送的来源和字节数。用户自己输入相同的标头也不会折叠成回传。
use super::*;

pub(super) struct Receipt {
    returning:bool,
    followup:bool,
    parts:Vec<(String,usize)>,
}

impl Session {
    pub fn mark_receipt(&mut self,returning:bool,followup:bool,answers:&[(String,String)]) {
        if followup || !answers.is_empty() {
            let parts=answers.iter().map(|(label,text)|(label.clone(),text.len())).collect();
            self.receipts.insert(self.turns.len(),Receipt { returning,followup,parts });
        }
    }

    pub(super) fn save_receipts(&self)->String {
        self.receipts.iter().filter(|&(&i,_)|i<self.turns.len() || !self.native.inflight.is_empty())
            .map(|(index,r)|{
                let parts=r.parts.iter().map(|(name,n)|format!("[{},{n}]",quote(name))).collect::<Vec<_>>().join(",");
                format!("[{index},{},{},[{parts}]]",r.returning,r.followup)
            }).collect::<Vec<_>>().join(",")
    }

    pub(super) fn read_receipts(&mut self,j:&Json) {
        for row in j.arr() {
            let [i,Json::Bool(returning),Json::Bool(followup),entries]=row.arr() else { continue };
            let index=i.u64() as usize;
            if i.num()!=Some(index as f64) || index>=self.turns.len() || entries.arr().len()>2 || entries.arr().is_empty() && (*returning || !*followup) { continue }
            let parts=entries.arr().iter().map(|v|{
                let [name,n]=v.arr() else { return None };
                Some((name.str()?.to_owned(),n.num()? as usize))
            }).collect::<Option<_>>();
            if let Some(parts)=parts { self.receipts.insert(index,Receipt { returning:*returning,followup:*followup,parts }); }
        }
    }
}

impl Receipt {
    pub(super) fn record(&self,mut text:&str)->Option<Record> {
        let mut answers=vec![];
        for (label,size) in self.parts.iter().rev() {
            let pos=text.len().checked_sub(*size)?;
            let (head,body)=text.split_at_checked(pos)?;
            text=head.strip_suffix(&format!("\n\n〔来自 {label} 的回复〕\n"))?;
            answers.push((label.clone(),body.to_owned()));
        }
        answers.reverse();
        if self.returning && self.followup && answers.is_empty() { return None }
        Some(Record::Receipt { prompt:text.into(),returning:self.returning,followup:self.followup,answers })
    }
}

#[cfg(test)]
#[test]
fn restore_receipts_without_adding_fake_questions() {
    let mut s=Session::direct();
    let prompt="正常输入\n\n〔来自 另一栏 的回复〕\n也是输入";
    s.append(prompt.into(),"开始".into(),vec![]);
    s.mark_receipt(true,false,&[("左栏 Codex".into(),"检查结果".into()),("右栏 Claude".into(),"甲\n乙".into())]);
    s.append(format!("{prompt}\n\n〔来自 左栏 Codex 的回复〕\n检查结果\n\n〔来自 右栏 Claude 的回复〕\n甲\n乙"),"汇总".into(),vec![]);
    let data=Json::parse(&s.snapshot()).unwrap();
    let h=crate::history::History::gemini(&Session::load(&data).unwrap(),Path::new("."));
    assert_eq!(h.questions.len(),1);
    assert_eq!(h.rows.iter().filter(|row|row.text.contains("已回传")).count(),2);
}
