//! 只有在原链接上松开鼠标才打开。右键菜单保留点击时的工作树和目标。
use super::*;
use crate::{language::tr,reader::links::{Format,Link,Target}};
mod apps;
pub(super) use apps::{Choice,Editor,Program,installed,executable};
#[cfg(test)]
use apps::editor_command;
use std::{path::{Component,Path},sync::{Arc,OnceLock}};

#[derive(Clone,Debug,PartialEq)]
pub(super) enum Action { Open, Browser, System, Reveal, Once(Program), Choose, Copy, Relative, Name, Label }

#[derive(Clone)]
pub(super) struct Item {
    pub hwnd:HWND,
    key:u64,
    pub panel:Option<HWND>,
    root:PathBuf,
    link:Link,
    resolved:Arc<OnceLock<Option<PathBuf>>>,
}

pub(super) struct Press { item:Item,x:f32,y:f32 }

#[cfg(test)]
thread_local! {
    pub(super) static CLICKED:RefCell<Option<(String,Action,Option<String>)>>=const {RefCell::new(None)};
}

impl App {
    fn link_item(&self,x:f32,y:f32)->Option<Item> {
        if !self.body_visible() || self.commands_visible() { return None }
        let (w,h)=(self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
        if self.starter(w,h).is_some() || y>=h-self.composer(h)-FOOT-self.task_bar()-self.file_bar()-self.feedback_height()-self.chat.tasks.question_height(h) { return None }
        let link=self.reader.link_at(x,y)?.clone();
        if let Some(item)=&self.link_tip && item.link==link && item.key==self.chat.key && item.root==self.directory {
            return Some(item.clone())
        }
        Some(Item { panel:None,hwnd:self.hwnd,key:self.chat.key,root:self.directory.clone(),link,resolved:Default::default() })
    }

    pub(super) fn arm_link(&mut self,x:f32,y:f32) {
        self.link_press=self.link_item(x,y).map(|item|Press { item,x,y });
    }

    pub(super) fn drag_link(&mut self,x:f32,y:f32) {
        if self.link_press.as_ref().is_some_and(|p|(x-p.x).abs().max((y-p.y).abs())>=4.) { self.link_press=None; }
    }

    pub(super) fn hover_link(&mut self,x:f32,y:f32)->bool {
        let next=self.link_item(x,y);
        if let Some(item)=&next {
            unsafe { SetCursor(LoadCursorW(None,IDC_HAND).ok()); }
            if self.link_tip.as_ref().is_some_and(|old|Arc::ptr_eq(&old.resolved,&item.resolved)) { return false }
            if self.link_tip.is_none() {
                let mut track=TRACKMOUSEEVENT { cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:self.hwnd,..Default::default() };
                unsafe { let _=TrackMouseEvent(&mut track); }
            }
            if let Target::File { path,.. }=&item.link.target {
                // 悬停只查一次。快速划过就跳过，后台查找不阻塞鼠标移动。
                let (root,path,cache,hwnd)=(item.root.clone(),path.clone(),item.resolved.clone(),self.hwnd.0 as usize);
                let _=std::thread::Builder::new().name("link-preview".into()).spawn(move||{
                    std::thread::sleep(std::time::Duration::from_millis(70));
                    if Arc::strong_count(&cache)==1 { return }
                    let key=(root.clone(),path.clone());
                    let now=Instant::now();
                    static RECENT:std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(PathBuf,String),(Instant,Option<PathBuf>)>>>=std::sync::LazyLock::new(Default::default);
                    let cached=RECENT.lock().ok().and_then(|map|map.get(&key).filter(|(at,_)|at.elapsed().as_secs()<10).map(|(_,v)|v.clone()));
                    let value=cached.unwrap_or_else(||resolve_while(&root,&path,||Arc::strong_count(&cache)==1));
                    if Arc::strong_count(&cache)==1 { return }
                    if let Ok(mut map)=RECENT.lock() {
                        if map.len()>=128 { map.clear(); }
                        map.insert(key,(now,value.clone()));
                    }
                    let _=cache.set(value);
                    if Arc::strong_count(&cache)>1 { unsafe { let _=InvalidateRect(Some(HWND(hwnd as _)),None,false); } }
                });
            }
        } else if self.link_tip.is_none() { return false }
        self.link_tip=next;
        true
    }

    pub(super) fn take_link(&mut self,lp:LPARAM,right:bool)->Option<Item> {
        let (x,y)=(lp.0 as i16 as f32/self.scale,(lp.0>>16) as i16 as f32/self.scale);
        self.drag_link(x,y);
        let press=self.link_press.take();
        let item=self.link_item(x,y)?;
        if !right {
            let p=press?;
            if !self.selecting || p.item.key!=item.key || p.item.root!=item.root || p.item.link!=item.link || self.reader.has_selection() { return None }
            return Some(p.item)
        }
        Some(item)
    }
}

fn resolve(root:&Path,path:&str)->Option<PathBuf> { resolve_while(root,path,||false) }

fn resolve_while(root:&Path,path:&str,cancel:impl Fn()->bool)->Option<PathBuf> {
    let path=Path::new(path);
    if path.components().any(|c|{
        let std::path::Component::Normal(name)=c else { return false };
        let name=name.to_string_lossy().split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        matches!(name.as_str(),"CON"|"NUL"|"AUX"|"PRN"|"CONIN$"|"CONOUT$") ||
            (name.starts_with("LPT") || name.starts_with("COM")) && name.len()==4 && name.as_bytes()[3].is_ascii_digit()
    }) { return None }
    let full=std::path::absolute(root.join(path)).ok()?;
    if !matches!(full.components().next()?,Component::Prefix(p) if matches!(p.kind(),std::path::Prefix::Disk(_))) { return None }
    if path.components().all(|c|matches!(c,Component::Normal(_))) && !full.exists()
        && let Some(found)=suffix_file(root,path,&cancel) { return Some(found) }
    Some(full)
}

// 只比较完整路径段，不跟随链接或目录联接。源码、较短路径、字典序依次优先。
fn suffix_file(root:&Path,suffix:&Path,cancel:&impl Fn()->bool)->Option<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let leaf=suffix.file_name()?;
    let mut stack=vec![(root.to_owned(),0)];
    let mut visited=0;
    let mut best=None;
    while let Some((dir,depth))=stack.pop() {
        if cancel() { return None }
        let Ok(entries)=std::fs::read_dir(dir) else { continue };
        for e in entries.flatten() {
            visited+=1;
            if visited>24000 || cancel() { return None }
            let Ok(kind)=e.file_type() else { continue };
            if !kind.is_dir() && (!kind.is_file() || !e.file_name().eq_ignore_ascii_case(leaf)) { continue }
            if e.metadata().map_or(true,|m|m.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT.0!=0) { continue }
            if kind.is_dir() {
                if depth<12 && ![".git","target","node_modules"].iter().any(|name|e.file_name().eq_ignore_ascii_case(name)) { stack.push((e.path(),depth+1)); }
                continue
            }
            let path=e.path();
            let rel=path.strip_prefix(root).ok()?;
            let mut tail=rel.iter().rev();
            if !suffix.iter().rev().all(|part|tail.next().is_some_and(|v|v.eq_ignore_ascii_case(part))) { continue }
            let source=rel.iter().any(|part|part.eq_ignore_ascii_case("src") || part.eq_ignore_ascii_case("source"));
            let hit=(!source,rel.iter().count(),path);
            if best.as_ref().is_none_or(|old|hit<*old) { best=Some(hit); }
        }
    }
    best.map(|(_,_,path)|path)
}

fn reveal(path:&Path)->bool {
    let p=windows::core::HSTRING::from(path.as_os_str());
    unsafe {
        let id=ILCreateFromPathW(&p);
        if id.is_null() { return false }
        let ok=SHOpenFolderAndSelectItems(id,None,0).is_ok();
        ILFree(Some(id));
        ok
    }
}

impl Format {
    fn external(self)->bool { matches!(self,Self::Html|Self::Media|Self::Document|Self::Text) }
}

// 系统可能把 .html 关联给编辑器，浏览器以 HTTPS 协议的默认应用为准。
fn browser()->Option<PathBuf> {
    let mut buf=vec![0u16;32768];
    let mut len=buf.len() as u32;
    unsafe {
        AssocQueryStringW(ASSOCF_IS_PROTOCOL,ASSOCSTR_EXECUTABLE,w!("https"),w!("open"),Some(PWSTR(buf.as_mut_ptr())),&mut len).ok().ok()?;
    }
    let path=PathBuf::from(String::from_utf16(buf.get(..len.checked_sub(1)? as usize)?).ok()?);
    (path.is_absolute() && path.is_file() && path.extension()?.eq_ignore_ascii_case("exe")).then_some(path)
}

fn file_url(path:&Path)->String {
    use std::fmt::Write;
    let mut url=String::from("file:///");
    for b in path.to_string_lossy().bytes() {
        match b {
            b'\\'=>url.push('/'),
            b'/'|b':'|b'.'|b'-'|b'_'|b'~'|b'0'..=b'9'|b'A'..=b'Z'|b'a'..=b'z'=>url.push(b as char),
            _=>write!(url,"%{b:02X}").unwrap(),
        }
    }
    url
}

fn location(path:&Path,line:u32,col:u32)->String { format!("{}:{line}:{col}",path.display()) }

fn extension(path:&Path)->Option<String> { workspace::extension(path.extension()?.to_str()?) }

pub(super) fn restricted(ext:&str)->bool {
    Format::of(Path::new(&format!("file{ext}")))==Format::Restricted
}

// 文件名和最终目标都要检查，防止脚本借用文档后缀的符号链接进入 Shell。
fn safe(path:&Path)->bool {
    Format::of(path)!=Format::Restricted && path.canonicalize().is_ok_and(|p|Format::of(&p)!=Format::Restricted)
}

fn automatic(path:&Path,at:Option<(u32,u32)>,query:impl FnOnce(&str)->Option<String>)->Option<String> {
    let format=Format::of(path);
    if at.is_some() || !format.external() || !path.canonicalize().is_ok_and(|p|Format::of(&p).external()) { return None }
    query(&extension(path)?).filter(|id|!apps::notepad(id))
}

fn allowed(program:&Program,restricted:bool,at:Option<(u32,u32)>)->bool {
    (!restricted || matches!(program,Program::Editor(_))) && (at.is_none() || program.editor().is_some())
}

pub(super) struct Options {
    pub ext:String,
    pub choices:Vec<Choice>,
    pub checked:Option<usize>,
    pub restricted:bool,
}

pub(super) fn options(path:&Path,at:Option<(u32,u32)>,settings:bool)->Options {
    let ext=extension(path).unwrap_or_default();
    let (preferred,custom)=workspace::file_preferences(path);
    let restricted=restricted(&ext) || !settings && path.exists() && !safe(path);
    let custom=custom.as_ref().filter(|p|allowed(p,restricted,at));
    let mut editors=installed();
    editors.sort_by_key(|&ed|ed!=preferred);
    let system=if settings || restricted { None } else { automatic(path,at,apps::association) };
    let choices=apps::choices(&ext,restricted,&editors,custom,system.as_deref());
    let checked=custom.and_then(|p|choices.iter().position(|a|match p {
        Program::Exe(path)=>a.program.matches(&path.to_string_lossy()),
        Program::Handler { id,.. }=>a.program.matches(id),
        Program::Editor(_)=>&a.program==p,
    })).or_else(||system.as_ref().and_then(|id|apps::system_index(&choices,&ext,id)))
        .or_else(||(!settings && system.is_none()).then_some(0));
    Options { ext,choices,checked,restricted }
}

fn route(path:&Path,at:Option<(u32,u32)>,custom:Option<&Program>,launch:impl FnOnce(&Program)->bool,
    association:impl FnOnce(&str)->Option<String>,system:impl FnOnce()->bool,editor:impl FnOnce()->bool)->&'static str {
    let restricted=!safe(path);
    let custom=custom.filter(|p|allowed(p,restricted,at));
    if custom.is_some_and(launch) { return "" }
    let associated=!restricted && automatic(path,at,association).is_some();
    let ok=associated && system() || editor();
    match (custom.is_some(),ok) {
        (true,true)=>tr("指定应用不可用，已改用默认方式打开","App unavailable. Opened with the default instead."),
        (true,false)=>tr("指定应用和默认方式都无法打开文件","Both the selected app and the default failed."),
        (false,false)=>tr("无法打开文件，请检查默认应用","Cannot open file. Check the default app."),
        _=>"",
    }
}

pub(super) fn open_file(path:&Path,at:Option<(u32,u32)>)->&'static str {
    let (preferred,custom)=workspace::file_preferences(path);
    let edit=||preferred.launch(path,at) || installed().into_iter().any(|e|e!=preferred && e.launch(path,at));
    if path.is_dir() { return if edit() { "" } else { tr("未找到编辑器或无法启动","Editor missing or failed to start") } }
    if !path.is_file() { return tr("找不到文件，请核对路径","File not found. Check the path.") }
    route(path,at,custom.as_ref(),|p|p.launch(path,at),apps::association,||crate::sys::open(path),||edit() || Editor::Notepad.launch(path,None))
}

impl Item {
    pub(super) fn review(hwnd:HWND,key:u64,panel:HWND,root:PathBuf,relative:String)->Self {
        let resolved=Arc::new(OnceLock::from(Some(root.join(&relative))));
        Self { hwnd,key,panel:Some(panel),root,link:Link::local(relative),resolved }
    }

    pub(super) fn applications(&self)->Option<Options> {
        let Target::File { at,.. }=self.link.target else { return None };
        let path=self.path()?;
        if path.is_dir() {
            let choices=apps::choices("",true,&installed(),None,None);
            return Some(Options { ext:String::new(),choices,checked:None,restricted:true })
        }
        Some(options(&path,at,false))
    }

    fn path(&self)->Option<PathBuf> {
        let Target::File { path,.. }=&self.link.target else { return None };
        self.resolved.get_or_init(||resolve(&self.root,path)).clone()
    }

    pub(super) fn tip(&self)->String {
        if let Target::File { at,.. }=&self.link.target && let Some(Some(path))=self.resolved.get() {
            if let Some((line,col))=at { return location(path,*line,*col) }
            return path.display().to_string()
        }
        self.link.address()
    }

    pub(super) fn draw_tip(&self,p:&Paint,w:f32,bottom:f32) {
        let width=(w-32.).min(780.);
        if width<=16. { return }
        let text=self.tip();
        let mut metrics=Default::default();
        unsafe {
            let Ok(layout)=p.fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&p.fonts.small,width-16.,128.) else { return };
            if layout.GetMetrics(&mut metrics).is_err() { return }
            let height=(metrics.height.ceil()+8.).clamp(29.,128.);
            p.round(12.,bottom-height,width,height,6.,PAL.surface);
            // 保留末尾的文件名和行列号，即使超长路径也不会溢出提示框。
            p.gfx.dc.PushAxisAlignedClip(&rect(20.,bottom-height+4.,width-16.,height-8.),D2D1_ANTIALIAS_MODE_ALIASED);
            p.layout(20.,bottom-metrics.height-4.,&layout,PAL.link);
            p.gfx.dc.PopAxisAlignedClip();
        }
    }

    pub(super) fn title(&self)->String {
        if let Some(p)=self.path() && let Some(name)=p.file_name() { return name.to_string_lossy().into_owned() }
        self.link.address()
    }

    pub(super) fn options(&self)->Vec<(&'static str,Action)> {
        use Action::*;
        if matches!(self.link.target,Target::Web(_)) {
            return vec![(crate::language::tr("在浏览器中打开","Open in browser"),Open),(crate::language::tr("复制链接地址","Copy link"),Copy),(crate::language::tr("复制显示文字","Copy text"),Label)]
        }
        let mut rows=vec![(crate::language::tr("打开","Open"),Open),(crate::language::tr("在资源管理器中显示","Show in Explorer"),Reveal)];
        if self.path().is_some_and(|p|Format::of(&p)==Format::Html && (!p.exists() || safe(&p))) {
            rows.extend([(crate::language::tr("在浏览器中打开","Open in browser"),Browser),(crate::language::tr("用系统默认程序打开","Open with default app"),System)]);
        }
        rows.push((tr("复制完整路径","Copy path"),Copy));
        if self.path().is_some_and(|p|p.starts_with(&self.root)) { rows.push((crate::language::tr("复制相对路径","Copy relative path"),Relative)); }
        rows.push((crate::language::tr("复制文件名","Copy name"),Name));
        rows
    }

    fn copy_text(&self,action:&Action)->Option<String> {
        let text=match action {
            Action::Copy=>self.path().map_or_else(||self.link.address(),|p|p.to_string_lossy().into_owned()),
            Action::Relative=>self.path()?.strip_prefix(&self.root).ok()?.to_string_lossy().into_owned(),
            Action::Name=>self.path()?.file_name()?.to_string_lossy().into_owned(),
            Action::Label=>self.link.label.clone(),
            _=>return None,
        };
        Some(text)
    }

    fn run(&self,action:Action)->&'static str {
        if let Some(text)=self.copy_text(&action) {
            return if copy(self.hwnd,&text).is_ok() { crate::language::tr("已复制","Copied") } else { crate::language::tr("复制失败，请重试","Copy failed. Try again.") }
        }
        let opened=match &self.link.target {
            Target::Web(url)=>crate::sys::open(Path::new(url)),
            Target::File { at,.. }=>{
                let Some(path)=self.path() else { return crate::language::tr("无法识别这个本地路径","Unrecognized local path") };
                if !path.exists() { return crate::language::tr("找不到这个路径，请核对文件位置","File not found. Check its location.") }
                let dir=path.is_dir();
                let format=Format::of(&path);
                if action==Action::Open && !dir { return open_file(&path,*at) }
                match action {
                    Action::Reveal=>reveal(&path),
                    Action::Once(program)=>program.launch(&path,*at),
                    Action::Choose=>apps::open_with(self.panel.unwrap_or(self.hwnd),&path),
                    Action::Open if dir && safe(&path)=>crate::sys::open(&path),
                    Action::Browser|Action::System=>{
                        if dir || !format.external() || !path.canonicalize().is_ok_and(|p|Format::of(&p).external()) {
                            return crate::language::tr("此文件仅支持在编辑器或资源管理器中查看","Use an editor or File Explorer for this file.")
                        }
                        if action==Action::System { crate::sys::open(&path) }
                        else if let Some(exe)=browser() { std::process::Command::new(exe).arg(file_url(&path)).spawn().is_ok() }
                        else { return crate::language::tr("未找到默认浏览器，请检查系统设置","No default browser. Check system settings.") }
                    }
                    _=>false,
                }
            }
        };
        if opened { "" } else { crate::language::tr("打开失败，请检查路径或选择其他程序","Could not open. Check the path or choose another app.") }
    }

    pub(super) fn apply(self,action:Action) {
        if with_app(self.hwnd,|a|a.chat.key==self.key)!=Some(true) { return }
        if let Some(panel)=self.panel && !workspace::changes::valid_file(panel,self.key,self.path().as_deref()) { return }
        #[cfg(test)]
        if cfg!(test) {
            CLICKED.replace(Some((self.link.address(),action.clone(),self.copy_text(&action))));
            return
        }
        let info=self.run(action);
        if let Some(panel)=self.panel { return workspace::changes::file_hint(panel,info) }
        with_app(self.hwnd,|a|{ a.link_tip=None; a.info=info.into(); if !info.is_empty() { a.show_header_info(); } });
        unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
    }
}

#[test]
fn documents_use_association_except_notepad_and_fall_back_when_a_rule_breaks() {
    let tmp=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&tmp.0).unwrap();
    let doc=tmp.0.join("my notes.MD");
    std::fs::write(&doc,"").unwrap();
    for id in [None,Some(r"C:\Windows\notepad.exe"),Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App")] {
        assert_eq!(route(&doc,None,None,|_|panic!(),|ext|{ assert_eq!(ext,".md"); id.map(String::from) },||panic!(),||true),"");
    }
    let typora=||Some(r"C:\Program Files\Typora\Typora.exe".to_owned());
    let custom=Program::Exe(tmp.0.join("missing.exe"));
    assert_eq!(route(&doc,None,None,|_|panic!(),|_|typora(),||true,||panic!()),"");
    assert_eq!(route(&doc,None,None,|_|panic!(),|_|typora(),||false,||true),"");
    assert_eq!(route(&doc,None,Some(&custom),|_|true,|_|panic!(),||panic!(),||panic!()),"");
    let hint=route(&doc,None,Some(&custom),|app|app.launch(&doc,None),|_|typora(),||true,||panic!());
    assert!(!hint.is_empty());
    assert_eq!(route(&doc,Some((7,2)),Some(&custom),|_|panic!(),|_|panic!(),||panic!(),||true),"");
    for ext in ["rs","toml","json","css","luau","cpp","ts"] {
        let file=doc.with_extension(ext);
        std::fs::write(&file,"").unwrap();
        assert_eq!(route(&file,None,None,|_|panic!(),|_|panic!(),||panic!(),||true),"");
    }
}

#[test]
fn restricted_files_never_dispatch_to_shell_handlers_or_saved_executables() {
    let tmp=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&tmp.0).unwrap();
    for ext in ["exe","bat","cmd","ps1","lnk","msi","vbs","hta","scr","reg","com","js","py","url","sh","WSF","cpl"] {
        let file=tmp.0.join(format!("test.{ext}"));
        std::fs::write(&file,"").unwrap();
        assert!(!safe(&file));
        let custom=Program::Exe(std::env::current_exe().unwrap());
        assert_eq!(route(&file,None,Some(&custom),|_|panic!(),|_|panic!(),||panic!(),||true),"");
        assert!(!allowed(&Program::Handler { id:"test".into(),name:"app".into() },true,None));
        let editor=Program::Editor(Editor::Code);
        assert_eq!(route(&file,None,Some(&editor),|a|a==&editor,|_|panic!(),||panic!(),||panic!()),"");
    }
}

#[test]
#[ignore="只核对本机默认浏览器路径，不打开网页"]
fn live_default_browser() {
    let exe=browser().expect("未找到默认浏览器");
    eprintln!("默认浏览器 {}",exe.file_name().unwrap().to_string_lossy());
}

#[test]
fn short_file_links_resolve_by_components_under_the_current_tree() {
    let tmp=crate::config::TempDir(crate::config::temp_path());
    let root=&tmp.0;
    for name in ["docs/chrome.rs","src/ui/chrome.rs","src/ui/chrome/time.rs","src/notchrome/time.rs",
        ".git/src/chrome.rs","target/src/chrome.rs","node_modules/src/chrome.rs","src/ui/archrome.rs"] {
        let path=root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path,"").unwrap();
    }
    assert_eq!(resolve(root,"chrome.rs"),Some(root.join("src/ui/chrome.rs")));
    assert_eq!(resolve(root,r"chrome\time.rs"),Some(root.join("src/ui/chrome/time.rs")));
    let path=resolve(root,r"chrome\time.rs").unwrap();
    let command=editor_command(Path::new("Code.exe"),&path,Some((43,9)));
    assert_eq!(command.get_args().collect::<Vec<_>>(),["--goto",&format!("{}:43:9",root.join("src/ui/chrome/time.rs").display()).replace('/',"\\")]);
    assert_eq!(resolve(root,"CHROME.RS"),Some(root.join("src/ui/chrome.rs")));
    assert_eq!(resolve(root,"rome.rs"),Some(root.join("rome.rs")));
    std::fs::write(root.join("chrome.rs"),"").unwrap();
    assert_eq!(resolve(root,"chrome.rs"),Some(root.join("chrome.rs")));
}

#[test]
fn local_file_target_resolves_to_a_shell_item_without_launching_it() {
    let root=std::env::current_dir().unwrap();
    let file=resolve(&root,r"src\..\Cargo.toml").unwrap();
    assert_eq!(file,root.join("Cargo.toml"));
    assert!(file.is_file());
    assert!(resolve(&root,r"C:\Temp\NUL.txt").is_none());
    for ext in ["exe","lnk","bat","ps1","cmd","reg","js","url","EXE","scr","hta","py","other"] {
        let f=Format::of(&file.with_extension(ext));
        assert!(!f.external());
    }
    assert_eq!(file_url(Path::new(r"C:\A B\叶#%.html")),"file:///C:/A%20B/%E5%8F%B6%23%25.html");
    unsafe {
        CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok().unwrap();
        let id=ILCreateFromPathW(&windows::core::HSTRING::from(file.as_os_str()));
        assert!(!id.is_null());
        ILFree(Some(id));
        CoUninitialize();
    }
}
