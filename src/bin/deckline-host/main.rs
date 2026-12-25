#![windows_subsystem = "windows"]

include!("../deckline-workbench/backend.rs");
#[allow(dead_code)]
#[path="../deckline-workbench/style/palette.rs"]
mod style;
#[path="../deckline-workbench/journal.rs"]
mod journal;
mod server;

fn main() {
    if let Some(root)=std::env::var_os("DECKLINE_DATA_DIR").map(std::path::PathBuf::from).filter(|p|p.is_absolute()) {
        unsafe { std::env::set_var("LOCALAPPDATA",root); }
    }
    let mode=std::env::args().nth(1);
    if mode.is_some() { language::load(); }
    match mode.as_deref() {
        Some("--dispatch")=>{
            if !dispatch::submit() { std::process::exit(2); }
            println!("{}",language::tr("工作台已收件。请结束本轮，结果由工作台送回。","Accepted. End this turn and wait for the result."));
        }
        Some("--team")=>ask::serve(),
        Some("--files")=>gemini::files::serve(std::path::Path::new(&std::env::args().nth(2).unwrap_or_default())),
        Some("--gemini-hook")=>{
            let mut args=std::env::args().skip(2);
            gemini::gate::hook(&args.next().unwrap_or_default(),&args.next().unwrap_or_default());
        }
        _=>{ fault::install("host"); server::run(); }
    }
}
