//! 只读的 Gemini 自己没有搜索和列目录的工具，由后台补两个。按 MCP 约定一行一条 JSON，只看当前项目，不写任何东西。
use super::*;
use std::{ffi::OsStr,fs::{self,Metadata},io::BufRead,os::windows::fs::MetadataExt};

pub(super) const SERVER:&str="deckline-files";
/// 一次最多给多少处、多少个和多少字节，剩下的报个数，用 skip 接着取。
const HITS:usize=100;
const NAMES:usize=300;
const BYTES:usize=16*1024;
/// 一行只留这么多字，太长的取命中附近的一段。
const LINE:usize=200;
/// 比这大的多半是数据，不搜。
const BIG:u64=4*1024*1024;
/// 客户端三分钟不回就算失败，搜到这时候先把找到的交回去。
const SLOW:Duration=Duration::from_secs(20);

/// Gemini 开场看不到小工具的清单和参数，得直接告诉它。
const HOW:&str="〔工作台 · 只读会话〕\n这条会话不能运行命令，也不能改文件，试了会被拦下。找代码和文件用下面两个工具，已经接好，直接用 call_mcp_tool 叫，ServerName 写 deckline-files：\n\
- ToolName 写 search，在项目里搜一段文字，返回「文件:行号: 内容」。Arguments 里写 query（按原文匹配，不是正则），可以再加 path（只搜这个目录或文件）、glob（例如 *.rs）、ignore_case（true 不分大小写）、skip（跳过前多少处，取后面的）。\n\
- ToolName 写 list，看一个目录里有什么。Arguments 里写 path，加上 glob 就连下层一起按名字找，也可以加 skip。\n\
参数就这些，不用去翻别的说明文件。先搜到行号，再用读文件工具的起止行号只读那一段，不要整份读大文件。";

const HOW_EN:&str="〔Workbench · read-only chat〕\nThis chat can't run commands or change files. Attempts are blocked. To find code and files, use the two tools below. They are ready: call them with call_mcp_tool, with ServerName set to deckline-files:\n\
- ToolName search finds a piece of text in the project and returns file:line: content. Arguments takes query (matched literally, not as a regular expression), and optionally path (only this folder or file), glob (for example *.rs), ignore_case (true to ignore upper and lower case) and skip (how many matches to skip, to get the later ones).\n\
- ToolName list shows what is in a folder. Arguments takes path. With glob it also searches the folders below by name. skip works here too.\n\
These are all the parameters, so there is no need to look for other documentation. Search for the line number first, then read only that part with the start and end lines of your file viewing tool. Don't read a large file in full.";
pub(super) fn how()->&'static str { tr(HOW,HOW_EN) }

const TOOLS_EN:&str=r#"[{"name":"search","description":"Search the current project for a piece of text. Returns file:line: content. Read-only.","annotations":{"readOnlyHint":true},"inputSchema":{"type":"object","properties":{"query":{"type":"string","description":"The text to find, matched literally, not as a regular expression"},"path":{"type":"string","description":"Search only this folder or file. Leave it out for the whole project"},"glob":{"type":"string","description":"Search only files whose name matches, for example *.rs"},"ignore_case":{"type":"boolean","description":"Ignore upper and lower case"},"skip":{"type":"integer","description":"How many matches to skip"}},"required":["query"]}},{"name":"list","description":"Show what is in a folder of the current project. With glob it also searches the folders below by name. Read-only.","annotations":{"readOnlyHint":true},"inputSchema":{"type":"object","properties":{"path":{"type":"string","description":"The folder. Leave it out for the project root"},"glob":{"type":"string","description":"Find by name, for example *Service.lua"},"skip":{"type":"integer","description":"How many entries to skip"}}}}]"#;
const TOOLS:&str=r#"[{"name":"search","description":"在当前项目里搜一段文字，返回「文件:行号: 内容」。只读。","annotations":{"readOnlyHint":true},"inputSchema":{"type":"object","properties":{"query":{"type":"string","description":"要找的文字，按原文匹配，不是正则"},"path":{"type":"string","description":"只搜这个目录或文件，不写就搜整个项目"},"glob":{"type":"string","description":"只搜名字对得上的文件，例如 *.rs"},"ignore_case":{"type":"boolean","description":"不分大小写"},"skip":{"type":"integer","description":"跳过前多少处"}},"required":["query"]}},{"name":"list","description":"看当前项目的一个目录里有什么。写了 glob 就连下层一起按名字找。只读。","annotations":{"readOnlyHint":true},"inputSchema":{"type":"object","properties":{"path":{"type":"string","description":"目录，不写就是项目根目录"},"glob":{"type":"string","description":"按名字找，例如 *Service.lua"},"skip":{"type":"integer","description":"跳过前多少个"}}}}]"#;

/// 接给客户端的启动方式。
pub(super) fn server(exe:&Path,dir:&Path)->Option<String> {
    Some(format!(r#"{{"name":"{SERVER}","command":{},"args":["--files",{}],"env":[]}}"#,quote(exe.to_str()?),quote(dir.to_str()?)))
}

/// 终端里只读的那位用的：写进附加目录的工具配置，和放进会话里的说明。
pub(crate) fn watched(dir:&Path)->Option<(String,String)> {
    let exe=env::current_exe().ok()?.with_file_name("deckline-host.exe");
    Some((format!(r#"{{"mcpServers":{{"{SERVER}":{{"command":{},"args":["--files",{}]}}}}}}"#,quote(exe.to_str()?),quote(dir.to_str()?)),how().into()))
}

/// 界面上照普通的搜索和查看目录显示。
pub(super) fn shown<'a>(name:&'a str,args:&'a Json)->(&'a str,&'a Json) {
    if name!="call_mcp_tool" || field(args,"ServerName")!=SERVER { return (name,args) }
    (if field(args,"ToolName")=="list" { "list_dir" } else { "grep_search" },args.get("Arguments"))
}

pub(crate) fn serve(dir:&Path) {
    for line in std::io::stdin().lock().lines() {
        let Ok(line)=line else { return };
        let Some(m)=Json::parse(&line) else { continue };
        if m.get("method").str()!=Some("tools/call") { crate::ask::answer(&m,tr(TOOLS,TOOLS_EN),||tr("在当前项目里搜索和列目录，只读。","Searches and lists folders in the current project. Read-only.").into()); continue }
        let p=m.get("params");
        let done=match field(p,"name") {
            "search"=>search(dir,p.get("arguments"),SLOW),
            "list"=>list(dir,p.get("arguments"),SLOW),
            _=>Err(tr("没有这个工具","No such tool").into()),
        };
        crate::ask::text(&m.get("id").to_string(),done.as_ref().unwrap_or_else(|e|e),done.is_err());
    }
}

/// 要看的范围：项目根目录和起点，都换成真实位置，链接指到项目外的进不去。
fn scope(dir:&Path,args:&Json)->Result<(PathBuf,PathBuf),String> {
    let path=args.get("path").str().map(str::trim).filter(|s|!s.is_empty()).unwrap_or(".");
    match (dir.canonicalize(),dir.join(path).canonicalize()) {
        (Ok(root),Ok(start)) if start.starts_with(&root)=>Ok((root,start)),
        _=>Err(format!("{}{path}",tr("没有这个位置，或者它不在当前项目里：","No such place, or it is not in the current project: "))),
    }
}

fn local(root:&Path,file:&Path)->String { file.strip_prefix(root).unwrap_or(file).to_string_lossy().replace('\\',"/") }

fn link(meta:&Metadata)->bool { meta.file_attributes() & 0x400!=0 }

/// 编译缓存和依赖不搜。带 CACHEDIR.TAG 的目录是工具自己标明的缓存。
fn cache(dir:&Path,name:&OsStr)->bool { name==".git" || name=="node_modules" || dir.join("CACHEDIR.TAG").is_file() }

/// 一个目录里的东西，按名字排好，每次顺序都一样，skip 才接得上。
fn entries(dir:&Path)->Vec<(PathBuf,Metadata)> {
    let mut all=fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e|Some((e.path(),e.metadata().ok()?))).collect::<Vec<_>>();
    all.sort_by(|a,b|a.0.cmp(&b.0));
    all
}

/// 逐个看下层的文件。返回没进去的缓存目录，和是不是到时间了还没看完。
fn walk(root:&Path,start:&Path,until:Instant,mut each:impl FnMut(&Path,&Metadata))->(Vec<String>,bool) {
    let mut left=Vec::new();
    let mut dirs=vec![start.to_owned()];
    while let Some(dir)=dirs.pop() {
        if Instant::now()>=until { return (left,true) }
        let mut inner=Vec::new();
        for (path,meta) in entries(&dir) {
            if Instant::now()>=until { return (left,true) }
            if link(&meta) { continue }
            if meta.is_dir() {
                if cache(&path,path.file_name().unwrap_or_default()) { left.push(local(root,&path)); } else { inner.push(path); }
            } else { each(&path,&meta); }
        }
        dirs.extend(inner.into_iter().rev());
    }
    (left,false)
}

/// 名字对不对得上。`*` 是任意一段，`?` 是一个字，写了斜杠就按整条路径比。
fn matches(glob:&str,path:&str)->bool {
    let glob=glob.trim().replace('\\',"/").replace("**/","*").to_lowercase();
    let glob=glob.trim_start_matches("./");
    let path=path.to_lowercase();
    let name=if glob.contains('/') { &path } else { path.rsplit('/').next().unwrap_or(&path) };
    let (p,s)=(glob.chars().collect::<Vec<_>>(),name.chars().collect::<Vec<_>>());
    let (mut i,mut j,mut star)=(0,0,None);
    while j<s.len() {
        if p.get(i)==Some(&'*') { star=Some((i,j)); i+=1; }
        else if p.get(i).is_some_and(|&c|c=='?' || c==s[j]) { i+=1; j+=1; }
        // 对不上就让上一个 * 多吃一个字再试。
        else if let Some((at,from))=star { star=Some((at,from+1)); i=at+1; j=from+1; }
        else { return false }
    }
    p[i..].iter().all(|&c|c=='*')
}

/// 收结果：跳过前面的，装满就只数不收。
struct Page { skip:usize,most:usize,total:usize,shown:usize,full:bool,text:String }
impl Page {
    fn new(args:&Json,most:usize)->Self { Self { skip:args.get("skip").u64() as usize,most,total:0,shown:0,full:false,text:String::new() } }
    fn add(&mut self,row:impl FnOnce()->String) {
        self.total+=1;
        if self.total<=self.skip || self.full { return }
        let row=if self.shown<self.most { row() } else { String::new() };
        // 第一条再长也给，不然会一直停在这里。
        if row.is_empty() || self.shown>0 && self.text.len()+row.len()>=BYTES { self.full=true; return }
        self.text+=&row;
        self.text.push('\n');
        self.shown+=1;
    }
    fn rest(&self)->Option<String> {
        let next=self.skip+self.shown;
        (self.full && next<self.total).then(||if crate::language::is_en() { format!("{} more not listed. Set skip to {next} to go on, or narrow it down with path or glob.",self.total-next) }
            else { format!("还有 {} 没列出。接着看就把 skip 写成 {next}，或者用 path、glob 缩小范围。",self.total-next) })
    }
}

/// 命中的那一行，太长时留命中附近的一段。
fn excerpt(line:&str,at:usize)->String {
    let line=line.trim_end();
    if line.chars().count()<=LINE { return line.trim_start().into() }
    let from=line[..at.min(line.len())].char_indices().rev().nth(LINE/4).map_or(0,|(i,_)|i);
    format!("…{}…",line[from..].chars().take(LINE).collect::<String>())
}

fn search(dir:&Path,args:&Json,limit:Duration)->Result<String,String> {
    // 它看不到参数表，偶尔会凭印象写成别的名字。
    let query=["query","Query","pattern","Pattern","text"].iter().find_map(|k|args.get(k).str()).unwrap_or_default();
    if query.trim().is_empty() || query.contains(['\n','\r']) { return Err(tr("query 写要找的一段文字，不能空，也不能跨行","query is the text to find. It can't be empty or span lines").into()) }
    let (root,start)=scope(dir,args)?;
    let fold=args.get("ignore_case").bool();
    let wanted=if fold { query.to_lowercase() } else { query.into() };
    let glob=args.get("glob").str().filter(|s|!s.trim().is_empty());
    let mut page=Page::new(args,HITS);
    let (mut files,mut big)=(0,Vec::new());
    let mut look=|path:&Path,meta:&Metadata| {
        let name=local(&root,path);
        if glob.is_some_and(|g|!matches(g,&name)) { return }
        if meta.len()>BIG { big.push(name); return }
        let Ok(bytes)=fs::read(path) else { return };
        // 开头有空字节的是图片、程序这类，不是文字。
        if bytes[..bytes.len().min(8000)].contains(&0) { return }
        let text=String::from_utf8_lossy(&bytes);
        if !fold && !text.contains(&wanted) { return }
        let before=page.total;
        for (n,line) in text.lines().enumerate() {
            let at=if fold { line.to_lowercase().find(&wanted) } else { line.find(&wanted) };
            if let Some(at)=at { page.add(||format!("{name}:{}: {}",n+1,excerpt(line,line.floor_char_boundary(at)))); }
        }
        files+=usize::from(page.total>before);
    };
    let (left,slow)=if start.is_file() {
        let meta=start.metadata().map_err(|_|tr("打不开这个文件","Can't open this file").to_owned())?;
        look(&start,&meta);
        (Vec::new(),false)
    } else { walk(&root,&start,Instant::now()+limit,&mut look) };
    let mut text=if crate::language::is_en() {
        if page.total==0 { format!("\"{query}\" was not found. It is matched literally, not as a regular expression{}.\n",if fold { "" } else { ", and upper and lower case matter" }) }
        else { format!("{} matches in {files} files.\n{}",page.total,page.text) }
    } else if page.total==0 { format!("没有找到「{query}」。按原文匹配，不是正则{}。\n",if fold { "" } else { "，分大小写" }) }
        else { format!("共 {} 处，在 {files} 个文件里。\n{}",page.total,page.text) };
    if let Some(s)=page.rest() { text+=&format!("\n{s}"); }
    if slow { text+=&late(limit); }
    if !big.is_empty() { text+=&format!("{}{}",tr("\n有 {} 个文件超过 4 MB，没有搜：","\n{} files are over 4 MB and were not searched: ").replace("{}",&big.len().to_string()),big[..big.len().min(3)].join(tr("、",", "))); }
    text+=&skipped(&left);
    Ok(text)
}

fn late(limit:Duration)->String { tr("\n找了 {} 秒还没找完，剩下的没有看，上面的数也不全。请用 path 或 glob 缩小范围。","\nNot finished after {} seconds. The rest was not looked at, so the count above is incomplete. Narrow it down with path or glob.").replace("{}",&limit.as_secs().to_string()) }

fn skipped(left:&[String])->String {
    if left.is_empty() { return String::new() }
    format!("{}{}",tr("\n没有进这些缓存或依赖目录：","\nThese cache or dependency folders were skipped: "),left[..left.len().min(6)].join(tr("、",", ")))
}

fn list(dir:&Path,args:&Json,limit:Duration)->Result<String,String> {
    let (root,start)=scope(dir,args)?;
    if !start.is_dir() { return Err(tr("path 要写目录，读文件用读文件工具","path must be a folder. Use your file viewing tool to read a file").into()) }
    let size=|n:u64|if n<1024 { format!("{n} {}",tr("字节","bytes")) } else { format!("{} KB",n.div_ceil(1024)) };
    let mut page=Page::new(args,NAMES);
    let (mut left,mut slow)=(Vec::new(),false);
    if let Some(glob)=args.get("glob").str().filter(|s|!s.trim().is_empty()) {
        (left,slow)=walk(&root,&start,Instant::now()+limit,|path,meta|{
            let name=local(&root,path);
            if matches(glob,&name) { page.add(||format!("{name}  {}",size(meta.len()))); }
        });
    } else {
        for (path,meta) in entries(&start) {
            let name=local(&root,&path);
            page.add(||if link(&meta) { format!("{name}  {}",tr("链接，进不去","link, not followed")) } else if meta.is_dir() { format!("{name}/") } else { format!("{name}  {}",size(meta.len())) });
        }
    }
    let mut text=format!("{}\n{}",tr("共 {} 个。","{} entries.").replace("{}",&page.total.to_string()),page.text);
    if let Some(s)=page.rest() { text+=&format!("\n{s}"); }
    if slow { text+=&late(limit); }
    text+=&skipped(&left);
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lab(PathBuf);
    impl Drop for Lab { fn drop(&mut self) { let _=fs::remove_dir(self.0.join("project/out")); let _=fs::remove_dir_all(&self.0); } }
    fn lab(name:&str)->Lab {
        let root=env::temp_dir().join(format!("deckline-{name}-{}",std::process::id()));
        let _=fs::remove_dir_all(&root);
        for d in ["project/src/deep","project/target","project/.git","outside"] { fs::create_dir_all(root.join(d)).unwrap(); }
        for (path,text) in [("project/src/a.rs","fn save() {}\n// Save 说明\n"),("project/src/deep/b.rs","    save();\n"),("project/readme.md","save the file\n"),
            ("project/target/CACHEDIR.TAG",""),("project/target/c.rs","save();"),("project/.git/config","save"),("outside/secret.txt","save 秘密")] { fs::write(root.join(path),text).unwrap(); }
        fs::write(root.join("project/icon.bin"),b"\0\0save").unwrap();
        assert!(Command::new("cmd").args(["/c","mklink","/J"]).arg(root.join("project").join("out")).arg(root.join("outside")).stdout(Stdio::null()).status().unwrap().success());
        Lab(root)
    }
    fn args(s:&str)->Json { Json::parse(s).unwrap() }

    #[test]
    fn search_gives_lines_inside_the_project_and_says_what_it_skipped() {
        let lab=lab("search");
        let dir=lab.0.join("project");
        let find=|s:&str|search(&dir,&args(s),SLOW);
        let all=find(r#"{"query":"save"}"#).unwrap();
        assert!(all.starts_with("共 3 处，在 3 个文件里。\nreadme.md:1: save the file\nsrc/a.rs:1: fn save() {}\nsrc/deep/b.rs:1: save();\n"),"{all}");
        assert!(all.contains("没有进这些缓存或依赖目录：.git、target") && !all.contains("秘密"),"{all}");
        assert!(find(r#"{"query":"save","ignore_case":true,"glob":"*.rs","path":"src"}"#).unwrap().starts_with("共 3 处，在 2 个文件里。"));
        assert!(find(r#"{"Pattern":"save","path":"src/deep/b.rs"}"#).unwrap().contains("src/deep/b.rs:1: save();"),"单个文件也能搜");
        assert!(find(r#"{"query":"没有的东西"}"#).unwrap().contains("没有找到"));
        for bad in [r#"{"query":" "}"#,r#"{"query":"a\nb"}"#,r#"{"query":"save","path":".."}"#,r#"{"query":"save","path":"../outside"}"#,r#"{"query":"save","path":"out"}"#,r#"{"query":"save","path":"C:\\Windows"}"#] { assert!(find(bad).is_err(),"{bad}"); }
        assert!(search(&dir,&args(r#"{"query":"save"}"#),Duration::ZERO).unwrap().contains("还没找完"));
    }

    #[test]
    fn long_results_are_cut_and_the_rest_can_be_fetched() {
        let lab=lab("pages");
        let dir=lab.0.join("project");
        fs::write(dir.join("many.txt"),(1..=250).map(|n|format!("hit {n}\n")).collect::<String>()).unwrap();
        fs::write(dir.join("wide.txt"),format!("{}针{}","前".repeat(900),"后".repeat(900))).unwrap();
        let mut seen=Vec::new();
        let mut skip=0;
        loop {
            let text=search(&dir,&args(&format!(r#"{{"query":"hit ","skip":{skip}}}"#)),SLOW).unwrap();
            assert!(text.starts_with("共 250 处") && text.len()<BYTES+2048);
            let rows=text.lines().filter(|l|l.starts_with("many.txt:")).map(|l|l.rsplit(' ').next().unwrap().parse::<usize>().unwrap()).collect::<Vec<_>>();
            skip+=rows.len();
            seen.extend(rows);
            if skip==250 { assert!(!text.contains("没列出")); break }
            assert!(text.contains(&format!("还有 {} 没列出",250-skip)) && text.contains(&format!("skip 写成 {skip}")),"{text}");
        }
        assert_eq!(seen,(1..=250).collect::<Vec<_>>());
        let wide=search(&dir,&args(r#"{"query":"针"}"#),SLOW).unwrap();
        assert!(wide.contains('针') && wide.chars().count()<LINE+80,"{wide}");
    }

    #[test]
    fn list_shows_one_level_or_finds_names_below() {
        let lab=lab("list");
        let dir=lab.0.join("project");
        let top=list(&dir,&args("{}"),SLOW).unwrap();
        for row in [".git/","icon.bin  6 字节","out  链接，进不去","src/","target/"] { assert!(top.lines().any(|l|l==row),"{row}\n{top}"); }
        assert!(!top.contains("deep"));
        let found=list(&dir,&args(r#"{"glob":"*.rs"}"#),SLOW).unwrap();
        assert!(found.starts_with("共 2 个。\nsrc/a.rs") && found.contains("src/deep/b.rs") && found.contains("没有进这些"),"{found}");
        assert!(list(&dir,&args(r#"{"path":"out"}"#),SLOW).is_err() && list(&dir,&args(r#"{"path":"src/a.rs"}"#),SLOW).is_err());
        assert!(list(&dir,&args(r#"{"glob":"*.rs"}"#),Duration::ZERO).unwrap().contains("还没找完"));
        for (glob,path,ok) in [("*.rs","src/a.rs",true),("src/**/*.rs","src/a.rs",true),("src/**/*.rs","src/x/y/a.rs",true),("A?.lua","dir/ab.lua",true),("*.rs","a.rsx",false),("lib/*.rs","src/a.rs",false),("*a*b*c","xaybzc",true),("*a*b*c","xaybzd",false)] { assert_eq!(matches(glob,path),ok,"{glob} {path}"); }
    }
}
