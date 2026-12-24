//! result.usage 是单轮统计。modelUsage 是进程累计值，再相加会把前几轮重复算进去。
use super::Json;

#[derive(Default,Clone,Copy,Debug,PartialEq)]
pub struct Tokens {
    pub input:u64,
    pub read:u64,
    pub write:u64,
    pub output:u64,
    pub duration:u64,
    pub context:Option<(u64,u64)>,
}

impl Tokens {
    pub fn parse(j:&Json)->Option<Self> {
        let u=j.get("usage");
        let number=|k:&str|u.get(k).num().filter(|v|v.is_finite() && v.fract()==0. && *v>=0.).map(|v|v as u64);
        Some(Self {
            input:number("input_tokens")?,read:number("cache_read_input_tokens").unwrap_or_default(),
            write:number("cache_creation_input_tokens").unwrap_or_default(),output:number("output_tokens")?,
            duration:j.get("duration_ms").u64(),
            context:number("context_used").zip(number("context_size").filter(|n|*n>0)),
        })
    }

    pub fn total(self)->u64 { self.input.saturating_add(self.read).saturating_add(self.write).saturating_add(self.output) }

    pub fn fields(self)->String {
        let extra=self.context.map_or_else(String::new,|(used,size)|format!(r#","context_used":{used},"context_size":{size}"#));
        format!(r#","duration_ms":{},"usage":{{"input_tokens":{},"cache_read_input_tokens":{},"cache_creation_input_tokens":{},"output_tokens":{}{extra}}}"#,
            self.duration,self.input,self.read,self.write,self.output)
    }
}

#[derive(Default)]
pub struct Stats {
    pub last:Option<Tokens>,
    pub total:u64,
    pub counted:usize,
    pub missing:usize,
}

impl Stats {
    pub fn add(&mut self,current:Option<Tokens>) {
        self.last=current;
        if let Some(tokens)=current {
            self.total=self.total.saturating_add(tokens.total());
            self.counted+=1;
        } else { self.missing+=1; }
    }
}

#[test]
fn only_counts_each_result_once_including_cache() {
    let mut s=Stats::default();
    for _ in 0..2 {
        let j=Json::parse(r#"{"usage":{"input_tokens":2,"cache_read_input_tokens":20,"cache_creation_input_tokens":8,"output_tokens":3},"modelUsage":{"m":{"inputTokens":99}},"duration_ms":12}"#).unwrap();
        let t=Tokens::parse(&j).unwrap();
        assert_eq!(t.total(),33);
        s.add(Tokens::parse(&Json::parse(&format!("{{\"k\":1{}}}",t.fields())).unwrap()));
    }
    s.add(Tokens::parse(&Json::Null));
    assert_eq!((s.total,s.counted,s.missing,s.last),(66,2,1,None));
}
