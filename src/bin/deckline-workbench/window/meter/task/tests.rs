use super::*;

#[test]
#[ignore="本机性能测量"]
fn stage4_large_report() {
    let mut m=Meter::default();
    m.track(Report::default(),"Codex","test".into(),true,0,10,false);
    for n in 0..3000 {
        m.observe(&Event::Tool(Operation::local(&n.to_string(),"Read","".into(),State::Passed,"shared/SKILL.md","abcdef")));
    }
    m.end_step();
    let start=Instant::now();
    for _ in 0..100 { std::hint::black_box(m.report.rows(true)); }
    eprintln!("3000 calls, 100 draws {:?}",start.elapsed());
}

fn sample(n:u64)->Usage {
    Usage { input:Some(n*8),cached:Some(n*4),output:Some(n*2),total:Some(n*10),..Default::default() }
}

#[test]
fn cumulative_codex_and_single_claude_steps_share_one_clock_and_cost() {
    let report=Report::default();
    let mut a=Meter::default();
    a.last.tokens=Some(sample(10));
    a.track(report.clone(),"Codex","gpt-6.3-astra".into(),false,210,10,false);
    a.observe(&Event::Usage(sample(11)));
    a.observe(&Event::Usage(sample(13)));
    a.end_step();
    let mut b=Meter::default();
    b.track(report.clone(),"Claude","claude-sonnet-4-6".into(),true,0,14,true);
    b.observe(&Event::ClaudeUsage(crate::claude::usage::Tokens { input:4,read:6,write:2,output:8,..Default::default() }));
    b.end_step();
    report.finish();
    let rows=report.rows(true);
    assert!(rows[0].1.starts_with("50 Token"));
    assert!(rows[1].1.starts_with("50.0%"));
    assert!(rows[2].1.contains("2/2"));
    assert!(rows.iter().any(|r|r.1=="claude-sonnet-4-6"));
    assert_eq!(estimate("unknown",&sample(1),0),None);
    assert_eq!(estimate("gpt-6.3-astra",&sample(1),0),Some((0.0001136,0.0001136)));
    assert_eq!(a.report.rows(false),b.report.rows(false));
}

#[test]
fn late_model_confirmation_corrects_the_price_without_reopening_the_step() {
    let mut meter=Meter::default();
    meter.track(Report::default(),"Codex","gpt-6.3-astra".into(),true,0,10,false);
    meter.observe(&Event::Usage(sample(100)));
    meter.end_step();
    meter.observe(&Event::Settings(Settings {model:"gpt-6-luna".into(),effort:"low".into()}));
    meter.observe(&Event::Usage(sample(999)));
    let rows=meter.report.rows(true);
    assert!(rows[0].1.starts_with("1,000 "));
    assert!(rows[2].1.starts_with("$0.00014"),"{rows:?}");
    assert!(rows.iter().any(|r|r.1=="gpt-6-luna"));
}

#[test]
fn missing_and_reset_totals_do_not_bill_prior_turns() {
    let mut m=Meter::default();
    m.last.tokens=Some(sample(9));
    m.track(Report::default(),"Codex","gpt-6.3-astra".into(),false,0,0,false);
    m.observe(&Event::Usage(sample(2)));
    assert!(m.report.rows(false)[0].1.starts_with("—"));
    m.end_step();
    m.track(Report::default(),"Codex","gpt-6.3-astra".into(),false,0,0,false);
    m.end_step();
    m.track(Report::default(),"Codex","gpt-6.3-astra".into(),false,0,0,false);
    m.observe(&Event::Usage(sample(15)));
    assert!(m.report.rows(false)[1].1.contains("0/1"));
}

#[test]
fn review_large_codex_read_counts_the_same_before_and_after_packing() {
    let message=format!(r#"{{"params":{{"item":{{"type":"commandExecution","id":"1","command":"Get-Content -Encoding UTF8 ./tool/SKILL.md","status":"completed","exitCode":0,"aggregatedOutput":"{}"}}}}}}"#,"x".repeat(10000));
    let parsed=crate::json::Json::parse(&message).unwrap();
    let mut op=Operation::new(parsed.get("params").get("item").clone(),true).unwrap();
    assert!(op.read_summary().0.iter().any(|p|p=="./tool/SKILL.md"));
    op.pack(&message);
    assert_eq!(op.read_summary().0,["./tool/SKILL.md"]);
}

#[test]
fn review_skill_read_options_do_not_count_as_extra_files() {
    for command in ["cat -n a/SKILL.md","Get-Content -Encoding:UTF8 -LiteralPath:a/SKILL.md\r\n","gc -TotalCount 12 a/SKILL.md"] {
        assert_eq!(Operation::local("read","Bash","".into(),State::Passed,command,"abc").read_summary().0,["a/SKILL.md"],"{command}");
    }
    assert!(Operation::local("mixed","Bash","".into(),State::Passed,"cat a.txt\necho b/SKILL.md","").read_summary().0.is_empty());
    let mut m=Meter::default();
    m.track(Report::default(),"Claude","test".into(),true,0,0,false);
    let command=r#"Get-Content -Encoding UTF8 -LiteralPath "a folder\SKILL.md""#;
    m.observe(&Event::Tool(Operation::local("1","Bash","".into(),State::Passed,command,"abcdef")));
    m.end_step();
    let rows=m.report.rows(true);
    assert!(rows.iter().any(|r|r.0=="× 1" && r.1=="a folder"));
    assert!(rows.iter().any(|r|r.0=="文本估算" && r.1.starts_with("6 B")),"{rows:?}");
}

#[test]
fn skill_reads_require_success_and_count_one_receipt_per_operation() {
    let mut m=Meter::default();
    m.track(Report::default(),"Gemini","gemini-4-neon".into(),true,20,40,false);
    for (id,tool,state,path) in [("1","Read",State::Running,"a/SKILL.md"),("1","Read",State::Passed,"a/SKILL.md"),
        ("1","Read",State::Passed,"a/SKILL.md"),("2","view_file",State::Passed,"a/skill.md"),
        ("3","Read",State::Failed,"x/SKILL.md"),("4","Write",State::Passed,"y/SKILL.md"),
        ("5","Bash",State::Passed,"echo z/SKILL.md"),("6","Bash",State::Passed,"cat b/SKILL.md")] {
        m.observe(&Event::Tool(Operation::local(id,tool,"".into(),state,path,"abcdef")));
    }
    let rows=m.report.rows(true);
    assert!(rows.iter().any(|r|r.1.contains("3 次 · 1 次重复")),"{rows:?}");
    assert!(rows.iter().any(|r|r.0=="× 2" && r.1=="a"));
    assert!(rows.iter().any(|r|r.1.starts_with("12 B")));
    assert!(rows.iter().any(|r|r.0=="系统基线" && r.1.contains("未知")));
    m.end_step();
    m.end_step();
    assert!(m.report.0.borrow().steps[0].calls.is_empty());
    let after=m.report.rows(true);
    assert_eq!(rows.iter().find(|r|r.0=="技能读取"),after.iter().find(|r|r.0=="技能读取"));
    assert!(after.iter().any(|r|r.0=="× 2" && r.1=="a"));
    assert!(after.iter().any(|r|r.1.starts_with("12 B")));
}
