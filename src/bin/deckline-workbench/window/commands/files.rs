use super::*;
use std::sync::Arc;

pub(in crate::window) const READY:u32=WM_APP+174;
pub(super) struct Scan {
    _alive:Arc<()>,
    rx:Receiver<Vec<PathBuf>>,
}

fn score(path:&str,q:&str)->Option<usize> {
    let mut it=path.char_indices();
    let mut span=0;
    for c in q.chars() { span=it.find(|&(_,v)|v==c)?.0; }
    Some(span+path.len()+if path.contains(q) { 0 } else { 256 })
}

impl Scan {
    pub(super) fn start(hwnd:HWND,root:PathBuf,token:&str)->Self {
        use std::os::windows::fs::MetadataExt;
        let alive=Arc::new(());
        let cancel=Arc::downgrade(&alive);
        let q=token[1..].to_lowercase().replace('\\',"/");
        let target=hwnd.0 as usize;
        let (tx,rx)=mpsc::channel();
        std::thread::spawn(move ||{
            std::thread::sleep(std::time::Duration::from_millis(140));
            let mut best=Vec::new();
            let mut dirs=vec![(root.clone(),0)];
            let mut limit=24000;
            'scan: while let Some((dir,depth))=dirs.pop() {
                if cancel.strong_count()==0 { return }
                for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    if cancel.strong_count()==0 { return }
                    if limit==0 { break 'scan }
                    limit-=1;
                    let name=entry.file_name();
                    if name.to_string_lossy().starts_with('.') || name=="target" || name=="node_modules" { continue }
                    let Ok(meta)=entry.metadata() else { continue };
                    if meta.file_attributes()&0x400!=0 { continue }
                    if meta.is_dir() {
                        if depth<12 { dirs.push((entry.path(),depth+1)); }
                    } else if meta.is_file() && let Ok(path)=entry.path().strip_prefix(&root) {
                        let lower=path.to_string_lossy().to_lowercase().replace('\\',"/");
                        if let Some(s)=score(&lower,&q) { best.push((s,path.to_owned())); }
                    }
                }
            }
            best.sort_unstable();
            if tx.send(best.into_iter().take(24).map(|(_,p)|p).collect()).is_ok() {
                unsafe { let _=PostMessageW(Some(HWND(target as _)),READY,WPARAM(0),LPARAM(0)); }
            }
        });
        Self { _alive:alive,rx }
    }
}

impl App {
    pub(in crate::window) fn found_files(&mut self) {
        let menu=&mut self.commands;
        let Some(scan)=&menu.scan else { return };
        let Ok(paths)=scan.rx.try_recv() else { return };
        if menu.key!=self.chat.key || menu.token!=self.draft.text() || !menu.open { return }
        menu.scan=None;
        menu.entries=paths.into_iter().map(|p|Entry { name:String::new(),note:p.display().to_string(),run:Run::File(p) }).collect();
        if menu.entries.is_empty() { menu.entries=Menu::pick(0,&["attach"]).entries; }
        menu.hover=None;
    }
}

#[test]
fn contiguous_paths_rank_before_scattered_matches() {
    assert!(score("src/reader.rs","read")<score("src/readme/other.rs","read"));
    assert!(score("src/bin/main.rs","sbm").is_some());
    assert!(score("src/bin/main.rs","zz").is_none());
}
