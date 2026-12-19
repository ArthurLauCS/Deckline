//! 一次发送及后续协作共用这份内存统计，不把原文或工具输出另存一份。
use super::*;
use crate::{codex::{Event,usage::Usage},language::tr,operation::{Operation,State}};
use std::{collections::BTreeMap,rc::Rc};

#[derive(Default,Clone)]
pub(in crate::window) struct Report(Rc<RefCell<Task>>);

#[derive(Default)]
struct Task {
    steps:Vec<Step>,
    elapsed:Option<u64>,
}

struct Step {
    agent:&'static str,
    model:String,
    start:Instant,
    elapsed:Option<u64>,
    baseline:Option<Usage>,
    usage:Option<Usage>,
    writes:u64,
    // 规则、技能、历史、文件、其他工具、协作、用户问题。按可见字节粗估，不与服务端总量相加。
    bytes:[usize;7],
    calls:BTreeMap<String,Call>,
    skills:BTreeMap<String,(usize,usize)>,
}

#[derive(Default)]
struct Call {
    paths:Vec<String>,
    streamed:usize,
    returned:usize,
    passed:bool,
}

impl Step {
    fn operation(&mut self,op:&Operation) {
        if op.id.is_empty() { return }
        let c=self.calls.entry(op.id.clone()).or_default();
        let (paths,size)=op.read_summary();
        if !paths.is_empty() { c.paths=paths; }
        c.passed=op.state==State::Passed;
        c.returned=c.returned.max(size);
    }

    fn tokens(&self)->Option<Usage> {
        let u=self.usage.as_ref()?;
        if self.agent!="Codex" { return Some(u.clone()) }
        let b=self.baseline.as_ref()?;
        let delta=|a:Option<u64>,b:Option<u64>|a?.checked_sub(b?);
        Some(Usage { total:delta(u.total,b.total),input:delta(u.input,b.input),cached:delta(u.cached,b.cached),
            output:delta(u.output,b.output),reasoning:delta(u.reasoning,b.reasoning),context:u.context,window:u.window })
    }

    fn measure(&self,bytes:&mut [usize;7],skills:&mut BTreeMap<String,(usize,usize)>) {
        for (dst,n) in bytes.iter_mut().zip(self.bytes) { *dst+=n; }
        for (name,(count,size)) in &self.skills {
            let item=skills.entry(name.clone()).or_default();
            item.0+=count;
            item.1+=size;
        }
        for c in self.calls.values() {
            let n=c.streamed.max(c.returned);
            if !c.passed || c.paths.is_empty() { bytes[4]+=n; continue }
            let mut kinds=Vec::new();
            for path in &c.paths {
                let path=path.replace('\\',"/");
                let name=path.rsplit('/').next().unwrap_or_default();
                if name.eq_ignore_ascii_case("SKILL.md") {
                    let item=skills.entry(path.to_lowercase()).or_default();
                    item.0+=1;
                    if c.paths.len()==1 { item.1+=n; }
                    kinds.push(1);
                } else if ["AGENTS.md","CLAUDE.md","GEMINI.md","CLAUDE.local.md"].iter().any(|p|p.eq_ignore_ascii_case(name)) {
                    kinds.push(0);
                } else { kinds.push(3); }
            }
            // 一次读取多种文件时拿不到各自的返回量，合并在工具里。
            let kind=if kinds.iter().all(|k|*k==kinds[0]) { kinds[0] } else { 4 };
            bytes[kind]+=n;
        }
    }
}

// 2026-12-18 公开标准 API 美元价，每百万 Token。精确匹配型号，未知型号和缺字段的步骤不计价。
// developers.openai.com/api/docs/pricing · platform.claude.com/docs/en/about-claude/pricing · ai.google.dev/gemini-api/docs/pricing
fn estimate(model:&str,u:&Usage,writes:u64)->Option<(f64,f64)> {
    let (input,cached,output)=(u.input?,u.cached?,u.output?);
    let (normal,hit,out,write)=match model {
        "gpt-6.3-astra"=>(8.,0.4,40.,0.),
        "gpt-6.2-sol"=>(2.,0.1,10.,0.),
        "gpt-6.1-terra"=>(1.,0.05,5.,0.),
        "gpt-6-luna"=>(0.1,0.01,0.5,0.),
        "claude-opus-5-5"=>(4.,0.2,20.,5.),
        "claude-sonnet-5-5"=>(2.,0.1,10.,2.5),
        "claude-opus-4-8"|"claude-opus-4-7"|"claude-opus-4-6"|"claude-opus-4-5"=>(5.,0.5,25.,6.25),
        "claude-sonnet-5"=>(2.,0.2,10.,2.5),
        "claude-sonnet-4-6"|"claude-sonnet-4-5"=>(3.,0.3,15.,3.75),
        "gemini-4-carbon"=>(4.,0.2,20.,0.),
        "gemini-4-neon"=>(3.,0.15,15.,0.),
        _=>return None
    };
    let read=input.checked_sub(cached)?.checked_sub(writes)? as f64*normal+cached as f64*hit;
    let generated=output as f64*out;
    let base=read+generated;
    // 一步可能含多次请求，无法把整步输入都当作某一次长请求。缓存写入时长也可能未知。
    let low=base+writes as f64*write;
    let high=if model.starts_with("gpt-") && input>272_000 { read*2.+generated*1.5 }
        else { base+writes as f64*write*1.6 };
    Some((low/1e6,high/1e6))
}

fn price((a,b):(f64,f64))->String {
    if a==b { format!("${a:.5}") } else { format!("${a:.5}–${b:.5}") }
}

fn zero()->Usage {
    Usage { input:Some(0),cached:Some(0),output:Some(0),reasoning:Some(0),total:Some(0),..Default::default() }
}

impl Meter {
    pub(in crate::window) fn track(&mut self,report:Report,agent:&'static str,model:String,fresh:bool,history:usize,prompt:usize,relay:bool) {
        self.report=report;
        self.expanded=false;
        let mut task=self.report.0.borrow_mut();
        self.step=Some(task.steps.len());
        let baseline=if fresh { Some(zero()) } else if self.missing_baseline { None } else { self.last.tokens.clone() };
        let mut bytes=[0;7];
        if agent=="Codex" { bytes[0]=crate::protocol::STYLE_GUIDE.len(); }
        bytes[2]=history;
        bytes[if relay {5} else {6}]=prompt;
        task.steps.push(Step { agent,model,start:Instant::now(),elapsed:None,baseline,usage:None,writes:0,bytes,skills:Default::default(),calls:Default::default() });
    }

    pub(in crate::window) fn observe(&mut self,event:&Event) {
        let Some(index)=self.step else { return };
        let mut task=self.report.0.borrow_mut();
        let Some(s)=task.steps.get_mut(index) else { return };
        // thread/read 在完成通知之后才可能回报本轮实际型号。
        if s.elapsed.is_some() && !matches!(event,Event::Settings(_)|Event::Rerouted(_)) { return }
        match event {
            Event::Settings(v) if !v.model.is_empty()=>s.model=v.model.clone(),
            Event::Rerouted(id) if !id.is_empty()=>s.model=id.clone(),
            Event::Ready {model,..} if !model.is_empty()=>s.model=model.clone(),
            Event::Usage(u)=>s.usage=Some(u.clone()),
            Event::ClaudeUsage(t)=>{
                s.writes=t.write;
                s.usage=Some(Usage { input:Some(t.input.saturating_add(t.read).saturating_add(t.write)),output:Some(t.output),cached:Some(t.read),
                    total:Some(t.total()),context:t.context.map(|v|v.0),window:t.context.map(|v|v.1),..Default::default() });
            }
            Event::Tool(op)=>s.operation(op),
            Event::ToolOutput {item,delta}=>s.calls.entry(item.clone()).or_default().streamed+=delta.len(),
            _=>{}
        }
    }

    pub(in crate::window) fn end_step(&mut self) {
        let Some(index)=self.step else { return };
        if let Some(s)=self.report.0.borrow_mut().steps.get_mut(index).filter(|s|s.elapsed.is_none()) {
            s.elapsed=Some(s.start.elapsed().as_millis() as u64);
            // 收尾后只保留统计结果，不让每次重绘都重新遍历工具编号和文件路径。
            let mut bytes=[0;7];
            let mut skills=BTreeMap::new();
            s.measure(&mut bytes,&mut skills);
            s.bytes=bytes;
            s.skills=skills;
            s.calls.clear();
            self.missing_baseline=s.agent=="Codex" && s.usage.as_ref().and_then(|u|u.total).is_none();
        }
    }
}

#[cfg(test)]
mod tests;

type Row=(String,String,u32,Option<f32>);

impl Report {
    pub(in crate::window) fn finish(&self) {
        let mut t=self.0.borrow_mut();
        if let Some(s)=t.steps.first() { t.elapsed=Some(s.start.elapsed().as_millis() as u64); }
    }

    pub(in crate::window) fn rows(&self,expanded:bool)->Vec<Row> {
        let t=self.0.borrow();
        let Some(first)=t.steps.first() else { return vec![] };
        let mut total=0u64;
        let (mut input,mut hits)=(0u64,0u64);
        let (mut known,mut priced,mut cache)=(0,0,0);
        let mut cost=(0.,0.);
        let mut bytes=[0;7];
        let mut skills=BTreeMap::new();
        let mut details=Vec::new();
        let mut by_model:BTreeMap<(&str,&str),(usize,usize,u64)>=BTreeMap::new();
        for (i,s) in t.steps.iter().enumerate() {
            let u=s.tokens();
            let tokens=u.as_ref().and_then(|v|v.total);
            if let Some(n)=tokens { known+=1; total=total.saturating_add(n); }
            let rate=u.as_ref().and_then(|v|estimate(&s.model,v,s.writes));
            if let Some((a,b))=rate { cost.0+=a; cost.1+=b; priced+=1; }
            if let Some(v)=u && let (Some(a),Some(b))=(v.input,v.cached) && a>=b {
                input=input.saturating_add(a);
                hits=hits.saturating_add(b);
                cache+=1;
            }
            s.measure(&mut bytes,&mut skills);
            if expanded {
                let model=if s.model.is_empty() { tr("型号未知","Unknown model") } else { &s.model };
                let group=by_model.entry((s.agent,model)).or_default();
                group.0+=1;
                if let Some(n)=tokens { group.1+=1; group.2=group.2.saturating_add(n); }
                let time=s.elapsed.map_or_else(||tr("进行中","Running").into(),duration);
                details.push((format!("{} · {}",i+1,s.agent),model.to_string(),PAL.link,None));
                details.push((time,format!("{} Token · {}",count(tokens),rate.map_or_else(||tr("未计价","Unpriced").into(),price)),PAL.text,None));
            }
        }
        let n=t.steps.len();
        let elapsed=t.elapsed.unwrap_or_else(||first.start.elapsed().as_millis() as u64);
        let mut rows=Vec::new();
        let title=if expanded { tr("任务明细 ▴","Task ▴") } else { tr("任务明细 ▾","Task ▾") };
        let value=count((known>0).then_some(total));
        rows.push((title.into(),format!("{value} Token · {}",duration(elapsed)),PAL.link,None));
        if known<n { rows.push((tr("数据不全","Partial").into(),format!("{known}/{n} {}",tr("步有用量回报","steps reported")),PAL.gold,None)); }
        let share=if input>0 { format!("{:.1}%",hits as f64*100./input as f64) } else { "—".into() };
        rows.push((tr("任务缓存","Task cache").into(),format!("{share} · {cache}/{n} {}",tr("步","steps")),PAL.text,None));
        let amount=if priced>0 { price(cost) } else { tr("暂无可用费率或用量","Rate or usage unavailable").into() };
        rows.push((tr("估算参考","Estimate").into(),format!("{amount} · {priced}/{n} {}",tr("步","steps")),PAL.muted,None));
        let loads=skills.values().map(|x|x.0).sum::<usize>();
        rows.push((tr("技能读取","Skills").into(),format!("{loads} {} · {} {}",tr("次","reads"),loads-skills.len(),tr("次重复","repeated")),PAL.text,None));
        if expanded {
            rows.push((tr("计价口径","Pricing").into(),tr("标准 API 美元价，非账单","Standard API USD, estimate only").into(),PAL.muted,None));
            if n>1 {
                for ((agent,model),(steps,reported,amount)) in by_model {
                    rows.push((agent.into(),model.into(),PAL.link,None));
                    rows.push((tr("模型合计","Model total").into(),format!("{} Token · {reported}/{steps} {}",count((reported>0).then_some(amount)),tr("步","steps")),PAL.text,None));
                }
            }
            rows.extend(details);
            for (path,(times,size)) in skills {
                let name=path.rsplit('/').nth(1).unwrap_or(&path);
                rows.push((format!("× {times}"),name.into(),PAL.link,None));
                if size>0 {
                    let pct=size as f64*100./bytes.iter().sum::<usize>().max(1) as f64;
                    rows.push((tr("文本估算","Text share").into(),format!("{} B · {pct:.1}%",count(Some(size as u64))),PAL.muted,None));
                }
            }
            rows.push((tr("本地估算","Local estimate").into(),tr("按可见文本字节占比","Share of visible text bytes").into(),PAL.gold,None));
            let sum=bytes.iter().sum::<usize>();
            for (name,b) in [tr("规则","Rules"),tr("技能","Skills"),tr("对话历史","History"),tr("文件","Files"),tr("其他工具","Tools"),tr("协作输入","Team input"),tr("提问","Question")].into_iter().zip(bytes) {
                let fraction=b as f32/sum.max(1) as f32;
                rows.push((name.into(),format!("{:.1}% · {} B",fraction*100.,count(Some(b as u64))),PAL.text,Some(fraction)));
            }
            rows.push((tr("系统基线","System").into(),tr("未知，不计入上方估算","Unknown, excluded above").into(),PAL.muted,None));
        }
        rows
    }
}
