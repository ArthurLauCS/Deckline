//! 摘要只改变阅读顺序。原始行号、操作详情和回执保持不动。
use super::*;

pub(super) const BATCH:usize=usize::MAX;

pub(super) struct Batch {
    pub label:Row,
    pub end:usize,
    pub open:bool,
    pub warning:bool,
    counts:Counts,
}

#[derive(Default)]
struct Counts {
    running:std::collections::BTreeSet<usize>,
    paths:HashSet<String>,
    add:usize,del:usize,incomplete:bool,
    failed:usize,denied:usize,stopped:usize,unknown:usize,
}

impl Counts {
    // 活动行只会从运行中更新到运行中或最终结果，终态回执不会再覆盖。
    fn record(&mut self,history:&History,i:usize) {
        match history.rows[i].state {
            State::Running=>{ self.running.insert(i); }
            State::Failed=>self.failed+=1,
            State::Declined=>self.denied+=1,
            State::Stopped=>self.stopped+=1,
            State::Unknown=>self.unknown+=1,
            State::Passed=>{
                let edits=&history.tools[&i];
                self.paths.extend(edits.paths.iter().cloned());
                if let Some((a,d))=edits.lines { self.add+=a; self.del+=d; }
                else if !edits.paths.is_empty() { self.incomplete=true; }
            }
        }
    }
}

impl Batch {
    fn new(history:&History,start:usize,end:usize,open:bool)->Self {
        let mut counts=Counts::default();
        for i in start..end { counts.record(history,i); }
        Self::summarize(history,start,end,open,counts)
    }

    fn summarize(history:&History,start:usize,end:usize,open:bool,counts:Counts)->Self {
        let Counts {failed,denied,stopped,unknown,add,del,..}=counts;
        let paths=&counts.paths;
        let known=!counts.incomplete;
        let running=counts.running.len();
        let last=counts.running.last().and_then(|&i|history.rows[i].text.lines().next()).unwrap_or("").trim_start_matches("运行中").trim_start_matches([' ','·']);
        let count=end-start;
        let warning=failed+denied>0;
        let state=if running>0 { State::Running } else if failed>0 { State::Failed } else if denied>0 { State::Declined }
            else if stopped>0 { State::Stopped } else if unknown>0 { State::Unknown } else { State::Passed };
        use crate::language::tr;
        let mut text=if crate::language::is_en() { format!("{} {} {}",count-running,if count-running==1 { "step" } else { "steps" },if running>0 { "completed" } else { "run" }) }
            else if running>0 { format!("已完成 {} 步",count-running) } else { format!("已执行 {count} 步") };
        for (n,s) in [(failed,tr("失败","failed")),(denied,tr("被拒","denied")),(stopped,tr("停止","stopped")),(unknown,tr("结果未知","unknown"))] {
            if n>0 { text+=&format!(" · {n} {}{s}",tr("次","")); }
        }
        if running>0 {
            // 跑测试的那一步标题就是命令本身，补上动词才像一句话。
            let verb=if last.starts_with(|c:char|c.is_ascii()) { tr("运行 ","Run ") } else { "" };
            text+=&format!(" · {}{verb}{}",tr("正在","Now: "),crate::history::operation::shown(last));
        }
        else if !paths.is_empty() {
            text+=&format!(" · {}{} {}",tr("改 ",""),paths.len(),tr("个文件",if paths.len()==1 { "file changed" } else { "files changed" }));
            if known { text+=&format!(" (+{add} -{del})"); }
        }
        let label=Row { kind:Kind::Label,state,number:None,continued:false,details:None,text };
        Self {label,end,open,warning,counts}
    }
}

impl Reader {
    pub(super) fn group_tools(&mut self,from:usize) {
        if let Some((&head,b))=self.batches.range_mut(..=from).next_back()
            && !self.history.agent_rows.contains_key(&from) && !self.history.agent_controls.contains(&from) {
            let append=from==b.end && from+1==self.history.rows.len() && self.order.last()==Some(&(from,0));
            if append || (from<b.end && b.counts.running.remove(&from)) {
                if append {
                    b.end+=1;
                    if !b.open { self.order.pop(); }
                }
                let mut counts=std::mem::take(&mut b.counts);
                counts.record(&self.history,from);
                *b=Batch::summarize(&self.history,head,b.end,b.open,counts);
                self.invalidate(self.order.partition_point(|&(n,_)|n<head));
                return
            }
        }
        let mut start=from;
        if let Some((&head,b))=self.batches.range(..=from).next_back() && b.end>=from { start=head; }
        let mut end=from+1;
        while self.history.tools.contains_key(&end) { end+=1; }
        self.rebuild_tools(start,end,false);
    }

    pub(super) fn rebuild_tools(&mut self,start:usize,end:usize,show:bool) {
        let at=self.order.partition_point(|&(n,_)|n<start);
        let until=self.order.partition_point(|&(n,_)|n<end);
        let previous=self.batches.range(start..end).map(|(&k,b)|(k,b.open)).collect::<Vec<_>>();
        for &(k,_) in &previous { self.batches.remove(&k); }
        let mut rows=Vec::new();
        let mut i=start;
        while i<end {
            if self.history.agent_controls.contains(&i) { i+=1; continue }
            let mut stop=i;
            while stop<end && self.history.tools.contains_key(&stop) && !self.history.agent_rows.contains_key(&stop) { stop+=1; }
            if stop>i {
                let open=show || previous.iter().any(|&(k,open)|open && (i..stop).contains(&k));
                self.batches.insert(i,Batch::new(&self.history,i,stop,open));
                rows.push((i,BATCH));
                if !open { i=stop; continue }
            }
            stop=stop.max(i+1);
            for n in i..stop {
                rows.push((n,0));
                if self.expanded.contains(&n) {
                    let len=self.history.rows[n].details.as_ref().map_or(0,Vec::len);
                    rows.extend((1..=len).map(|d|(n,d)));
                }
            }
            i=stop;
        }
        let new_end=at+rows.len();
        let old=self.order.splice(at..until,rows).collect::<Vec<_>>();
        let remap=|pos:usize| {
            if pos<at { return pos }
            let Some(&(row,detail))=old.get(pos-at) else { return pos-until+new_end };
            let first=self.order.partition_point(|&(n,_)|n<row);
            if self.order.get(first).is_none_or(|v|v.0!=row) { return first.saturating_sub(1) }
            if detail==BATCH { return first }
            let header=usize::from(self.order[first].1==BATCH);
            if header>0 && !self.batches[&row].open { first } else { first+header+detail }
        };
        self.first=remap(self.first);
        if let Some(Anchor::Text((row,_),_))=&mut self.anchor { *row=remap(*row); }
        if let Some((a,b))=&mut self.select { a.0=remap(a.0); b.0=remap(b.0); }
        self.cache.retain(|&idx,_|idx<at);
        self.visible.clear();
        self.invalidate(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(n:usize,state:State)->Operation {
        Operation::local(&n.to_string(),"Bash",format!("第{n}次检查"),state,"pwd","输出内容")
    }

    #[test]
    fn asynchronous_workers_keep_the_original_row_until_result_or_turn_end() {
        let mut r=Reader::new(History::default());
        let codex=|item:&str|Operation::new(crate::json::Json::parse(item).unwrap(),true).unwrap();
        r.operation(tool(1,State::Passed),true);
        r.operation(codex(r#"{"id":"spawn","type":"collabAgentToolCall","tool":"spawnAgent","agent_role":"核对员","prompt":"查引用","receiver_thread_ids":["child"],"status":"completed"}"#),true);
        r.operation(tool(2,State::Passed),true);
        assert_eq!(r.order,[(0,BATCH),(1,0),(2,BATCH)]);
        assert!(r.history.live_agent().unwrap().contains("核对员"));
        r.operation(codex(r#"{"id":"poll","type":"collabAgentToolCall","tool":"wait","status":"completed","receiverThreadIds":["child"],"timedOut":true}"#),true);
        assert_eq!(r.history.agents.len(),1);
        r.operation(codex(r#"{"id":"wait","type":"collabAgentToolCall","tool":"wait","status":"completed","agents_states":{"child":{"status":"failed","message":"未通过"}}}"#),true);
        assert!(r.history.agents.is_empty());
        assert_eq!(r.history.rows[1].state,State::Failed);
        assert_eq!(r.order,[(0,BATCH),(1,0),(2,BATCH)]);
        let details=r.history.outputs[&1].load().unwrap();
        for text in ["查引用","未通过"] { assert!(details.iter().any(|v|v.text==text)); }
        for id in ["gem","gem2"] {
            r.operation(Operation::local(id,"invoke_subagent","子代理 · 审查".into(),State::Passed,"任务",r#"{"conversationId":"g"}"#),true);
            assert!(r.history.agents.contains_key("g"));
            if id=="gem" {
                r.operation(Operation::local("result","manage_subagents","结果".into(),State::Passed,"",r#"{"conversationId":"g","result":"通过"}"#),true);
                assert_eq!(r.history.rows[5].state,State::Passed);
            } else { r.finish(false); }
            assert!(r.history.agents.is_empty());
        }
    }

    #[test]
    fn reversed_results_and_stop_match_a_restored_batch() {
        let mut r=Reader::new(History::default());
        for n in 0..100 { r.operation(tool(n,State::Running),true); }
        for n in (1..100).rev() {
            r.operation(tool(n,if n%2==0 {State::Declined} else {State::Failed}),true);
        }
        assert!(r.row(0).text.contains("第0次检查"));
        r.finish(true);
        let label=r.row(0).text.clone();
        assert!(label.contains("50 次失败") && label.contains("49 次被拒") && label.contains("1 次停止"));
        let restored=Reader::new(r.history);
        assert_eq!(restored.row(0).text,label);
    }

    #[test]
    fn five_thousand_tool_updates() {
        let mut r=Reader::new(History::default());
        let clock=std::time::Instant::now();
        for n in 0..5000 {
            r.operation(tool(n,State::Running),true);
            r.operation(tool(n,if n%100==0 { State::Failed } else { State::Passed }),true);
        }
        eprintln!("5000 calls / 10000 events: {:?}",clock.elapsed());
        assert_eq!(r.order,[(0,BATCH)]);
        assert_eq!(r.row(0).text,"已执行 5000 步 · 50 次失败");
        assert_eq!(r.history.outputs.len(),5000);
        let rebuilt=Reader::new(r.history);
        assert_eq!(rebuilt.row(0).text,"已执行 5000 步 · 50 次失败");
    }

    #[test]
    fn all_operations_share_one_summary_with_failures_and_denials() {
        let mut r=Reader::new(History::default());
        for n in 0..20 {
            r.operation(tool(n,State::Running),true);
            assert_eq!(r.row(r.order.len()-1).state,State::Running);
            r.operation(tool(n,State::Passed),true);
        }
        assert_eq!(r.order,[(0,BATCH)]);
        assert_eq!(r.row(0).text,"已执行 20 步");
        r.operation(tool(21,State::Failed),true);
        r.operation(tool(22,State::Declined),true);
        r.operation(Operation::local("23","Bash","测试".into(),State::Passed,"cargo test","ok"),true);
        r.operation(Operation::local("24","Edit","写入".into(),State::Passed,"a.txt","ok"),true);
        for n in 25..28 { r.operation(tool(n,State::Passed),true); }
        assert_eq!(r.order,[(0,BATCH)]);
        assert_eq!(r.row(0).text,"已执行 27 步 · 1 次失败 · 1 次被拒 · 改 1 个文件");
        r.append("接下来",true);
        r.operation(Operation::local("28","Read","最后一步".into(),State::Passed,"b.txt","唯一输出"),true);
        let mut restored=Reader::new(r.history);
        assert_eq!(restored.order,r.order);
        restored.start_search("第13次".into());
        while restored.searching() { restored.search_slice(); }
        assert_eq!(restored.selected(),"第13次");
        assert!(restored.batches[&0].open && !restored.batches[&28].open);
        restored.start_search("唯一输出".into());
        while restored.searching() { restored.search_slice(); }
        assert_eq!(restored.selected(),"唯一输出");
        assert!(restored.batches[&28].open && restored.is_expanded(28));
    }

    #[test]
    fn the_running_step_reads_as_one_sentence_in_both_languages() {
        let label=|raw:&str|{
            let mut r=Reader::new(History::default());
            r.operation(Operation::new(crate::json::Json::parse(raw).unwrap(),false).unwrap(),true);
            let line=r.row(0).text.clone();
            r.start_search("python".into());
            while r.searching() { r.search_slice(); }
            assert_eq!(r.selected(),"python");
            (line,r.text(1).into_owned())
        };
        let raw=r#"{"type":"commandExecution","id":"a","command":"python -c 1","status":"inProgress"}"#;
        assert_eq!(label(raw),("已完成 0 步 · 正在执行 python -c 1".into(),"运行中 · 执行 python -c 1".into()));
        let test=raw.replace("-c 1","-m unittest");
        assert_eq!(label(&test).0,"已完成 0 步 · 正在运行 python -m unittest");
        crate::language::set(true);
        assert_eq!(label(raw),("0 steps completed · Now: Run python -c 1".into(),"Running · Run python -c 1".into()));
        assert_eq!(label(&test).0,"0 steps completed · Now: Run python -m unittest");
    }

    #[test]
    fn mcp_search_opens_one_step_and_locates_nested_arguments() {
        let mut r=Reader::new(History::default());
        let raw=r#"{"type":"mcpToolCall","id":"call","status":"completed","tool":"inspect","arguments":{"items":["目标文件"]},"result":{"structuredContent":{"ok":true}}}"#;
        r.operation(Operation::new(crate::json::Json::parse(raw).unwrap(),true).unwrap(),true);
        assert_eq!(r.order,[(0,BATCH)]);
        r.start_search("目标文件".into());
        while r.searching() { r.search_slice(); }
        assert_eq!(r.selected(),"目标文件");
        assert!(r.is_expanded(0));
    }

    #[test]
    fn one_file_two_edits_count_real_lines_once_per_change() {
        let mut r=Reader::new(History::default());
        let diff="--- a/f.rs\n+++ b/f.rs\n@@ -1,1 +1,2 @@\n-old\n+first\n+second\n";
        for id in ["a","b"] {
            r.operation(Operation::with_patch(id,"Edit","改文件".into(),State::Passed,"f.rs","成功",diff),true);
        }
        assert_eq!(r.row(0).text,"已执行 2 步 · 改 1 个文件 (+4 -2)");
        r.operation(tool(3,State::Running),true);
        assert!(r.row(0).text.contains("已完成 2 步"));
        r.finish(true);
        assert_eq!(r.row(0).state,State::Stopped);
        r.start_search("second".into());
        while r.searching() { r.search_slice(); }
        assert_eq!(r.selected(),"second");
        assert_eq!(r.search_count(),Some((1,2)));
    }

    #[test]
    fn group_clicks_and_nested_details_keep_question_positions() {
        let fonts=Fonts::new().unwrap();
        let mut r=Reader::new(History::default());
        r.width=430.;
        r.height=600.;
        for i in 0..4 { r.operation(tool(i,State::Passed),true); }
        r.begin("下一轮","Codex");
        r.layout(&fonts).unwrap();
        r.down(60.,HEADER+18.);
        assert_eq!(r.order[1],(0,0));
        r.expand(0,r.history.outputs[&0].load().unwrap());
        assert_eq!(r.order[2],(0,1));
        r.layout(&fonts).unwrap();
        r.down(60.,HEADER+18.);
        assert_eq!(r.order[1],(4,0));
        r.jump(r.history.questions[0].0);
        assert_eq!(r.order[r.first],(4,0));
        r.jump(0);
        r.layout(&fonts).unwrap();
        r.down(60.,HEADER+18.);
        assert_eq!(r.order[2],(0,1));
        assert!(r.history.outputs[&0].load().unwrap().iter().any(|row|row.text=="输出内容"));
    }
}
