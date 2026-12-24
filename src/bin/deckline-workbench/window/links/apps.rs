//! Windows 关联只在打开文件或展开菜单时查询。设置只存本机程序路径、编辑器键或 Shell 处理程序标识。
use super::*;
use windows::core::{HSTRING,PCWSTR};
use windows::Win32::System::Registry::*;
use std::process::Command;

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub(in crate::window) enum Editor { #[default] Code, Cursor, Windsurf, Zed, NotepadPlus, Sublime, Notepad }

impl Editor {
    const ALL:[Self;6]=[Self::Code,Self::Cursor,Self::Windsurf,Self::Zed,Self::NotepadPlus,Self::Sublime];

    fn spec(self)->(&'static str,&'static str,&'static str,&'static str) {
        match self {
            Self::Code=>("code","VS Code","Microsoft VS Code","Code.exe"),
            Self::Cursor=>("cursor","Cursor","Cursor","Cursor.exe"),
            Self::Windsurf=>("windsurf","Windsurf","Windsurf","Windsurf.exe"),
            Self::Zed=>("zed","Zed","Zed","Zed.exe"),
            Self::NotepadPlus=>("notepad++","Notepad++","Notepad++","notepad++.exe"),
            Self::Sublime=>("sublime","Sublime Text","Sublime Text","sublime_text.exe"),
            Self::Notepad=>("notepad",tr("记事本","Notepad"),"System32","notepad.exe"),
        }
    }
    pub fn key(self)->&'static str { self.spec().0 }
    pub fn label(self)->&'static str { self.spec().1 }
    pub fn parse(key:&str)->Option<Self> {
        Self::ALL.into_iter().chain([Self::Notepad]).find(|e|e.key()==key)
    }
    fn identify(path:&Path)->Option<Self> {
        let file=path.file_name()?;
        Self::ALL.into_iter().chain([Self::Notepad]).find(|e|file.eq_ignore_ascii_case(e.spec().3))
    }

    fn executable(self)->Option<PathBuf> {
        let (_,_,folder,file)=self.spec();
        if self==Self::Notepad {
            return std::env::var_os("SystemRoot").map(|p|PathBuf::from(p).join(folder).join(file)).filter(|p|p.is_file())
        }
        let key=HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{file}"));
        for root in [HKEY_CURRENT_USER,HKEY_LOCAL_MACHINE] {
            let mut buf=[0u16;2048];
            let mut bytes=std::mem::size_of_val(&buf) as u32;
            if unsafe { RegGetValueW(root,&key,PCWSTR::null(),RRF_RT_REG_SZ|RRF_RT_REG_EXPAND_SZ,None,Some(buf.as_mut_ptr().cast()),Some(&mut bytes)) }==ERROR_SUCCESS {
                let path=PathBuf::from(String::from_utf16_lossy(&buf[..(bytes as usize/2).saturating_sub(1)]).trim_matches('"'));
                if Self::identify(&path)==Some(self) && executable(&path) && path.is_file() { return Some(path) }
            }
        }
        let paths=std::env::var_os("PATH").unwrap_or_default();
        let local=std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let roots=[local.as_ref().map(|p|p.join("Programs")),std::env::var_os("ProgramFiles").map(PathBuf::from),
            std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),local];
        roots.into_iter().flatten().flat_map(|p|{
            let dir=p.join(folder);
            let mut dirs=vec![dir.clone()];
            if self==Self::Zed { dirs.push(dir.join("bin")); }
            if self==Self::Sublime { dirs.push(p.join("Sublime Text 3")); }
            dirs
        }).chain(std::env::split_paths(&paths)).map(|p|p.join(file)).find(|p|executable(p) && p.is_file())
    }

    fn running(self)->Option<crate::editors::Editor> {
        match self {
            Self::Code=>Some(crate::editors::Editor::Code),
            Self::Cursor=>Some(crate::editors::Editor::Cursor),
            _=>None,
        }
    }

    pub fn launch(self,path:&Path,at:Option<(u32,u32)>)->bool {
        if let Some(exe)=self.executable() { return editor_command(&exe,path,at).spawn().is_ok() }
        let Some(ed)=self.running() else { return false };
        let mut scan=crate::editors::Scanner::default();
        scan.scan(&Default::default());
        scan.launch_at(ed,path,at)
    }
}

pub(in crate::window) fn installed()->Vec<Editor> {
    let wins=crate::editors::Scanner::default().scan(&Default::default());
    Editor::ALL.into_iter().filter(|ed|ed.executable().is_some() || ed.running().is_some_and(|e|wins.iter().any(|w|w.editor==e))).collect()
}

pub(super) fn editor_command(exe:&Path,path:&Path,at:Option<(u32,u32)>)->Command {
    let mut cmd=Command::new(exe);
    match (Editor::identify(exe),at) {
        (Some(Editor::Code|Editor::Cursor|Editor::Windsurf),Some((l,c)))=>{ cmd.arg("--goto").arg(location(path,l,c)); }
        (Some(Editor::Zed|Editor::Sublime),Some((l,c)))=>{ cmd.arg(location(path,l,c)); }
        (Some(Editor::NotepadPlus),Some((l,c)))=>{ cmd.arg(format!("-n{l}")).arg(format!("-c{c}")).arg(path); }
        _=>{ cmd.arg(path); }
    }
    cmd
}

pub(in crate::window) fn executable(path:&Path)->bool {
    path.is_absolute() && path.extension().is_some_and(|s|s.eq_ignore_ascii_case("exe")) &&
        path.to_str().is_some_and(|s|!s.starts_with(r"\\") && !s.contains(['|','"']) && !s.chars().any(char::is_control))
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub(in crate::window) enum Program {
    Editor(Editor),
    Exe(PathBuf),
    Handler { id:String,name:String },
}

impl Program {
    pub fn name(&self)->String {
        match self {
            Self::Editor(e)=>e.label().into(),
            Self::Exe(p)=>p.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            Self::Handler { name,.. }=>name.clone(),
        }
    }
    pub fn stored(&self)->String {
        match self {
            Self::Editor(e)=>format!("editor:{}",e.key()),
            Self::Exe(p)=>p.display().to_string(),
            Self::Handler { id,name }=>format!("handler:{id}|{name}"),
        }
    }
    pub fn read(value:&str)->Option<Self> {
        if let Some(key)=value.strip_prefix("editor:") { return Editor::parse(key).map(Self::Editor) }
        if let Some(value)=value.strip_prefix("handler:") {
            let (id,name)=value.split_once('|')?;
            if id.is_empty() || name.is_empty() || name.contains('|') || value.chars().any(char::is_control) { return None }
            return Some(Self::Handler { id:id.into(),name:name.into() })
        }
        executable(Path::new(value)).then(||Self::Exe(value.into()))
    }
    pub(super) fn matches(&self,id:&str)->bool {
        match self {
            Self::Editor(e)=>Editor::identify(Path::new(id))==Some(*e),
            Self::Exe(p)=>p.as_os_str().eq_ignore_ascii_case(std::ffi::OsStr::new(id)),
            Self::Handler { id:key,.. }=>key.eq_ignore_ascii_case(id),
        }
    }
    pub(super) fn editor(&self)->Option<Editor> {
        match self {
            Self::Editor(e)=>Some(*e),
            Self::Exe(p)=>Editor::identify(p),
            Self::Handler { id,.. }=>Editor::identify(Path::new(id)),
        }
    }
    pub(super) fn launch(&self,path:&Path,at:Option<(u32,u32)>)->bool {
        match self {
            Self::Editor(e)=>e.launch(path,at),
            Self::Exe(p)=>safe(path) && executable(p) && p.is_file() && editor_command(p,path,at).spawn().is_ok(),
            Self::Handler { id,.. }=>safe(path) && extension(path).is_some_and(|ext|{
                let Some((_,handler))=handlers(&ext).into_iter().find(|(key,_)|key.eq_ignore_ascii_case(id)) else { return false };
                if at.is_some() && self.editor().is_some() && executable(Path::new(id)) {
                    return editor_command(Path::new(id),path,at).spawn().is_ok()
                }
                file_data(path).is_ok_and(|data|unsafe { handler.Invoke(&data).is_ok() })
            }),
        }
    }
}

fn file_data(path:&Path)->Result<IDataObject> {
    unsafe {
        let item:IShellItem=SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()),None)?;
        item.BindToHandler(None,&BHID_DataObject)
    }
}

fn take_string(raw:PWSTR)->Option<String> {
    if raw.is_null() { return None }
    unsafe {
        let text=raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        text.filter(|s|!s.is_empty())
    }
}

fn handlers(ext:&str)->Vec<(String,IAssocHandler)> {
    let mut apps=Vec::new();
    unsafe {
        let Ok(list)=SHAssocEnumHandlers(&HSTRING::from(ext),ASSOC_FILTER_RECOMMENDED) else { return apps };
        loop {
            let mut slot=[None];
            let mut count=0;
            if list.Next(&mut slot,Some(&mut count)).is_err() || count==0 { break }
            let Some(handler)=slot[0].take() else { break };
            if let Some(id)=handler.GetName().ok().and_then(take_string) { apps.push((id,handler)); }
        }
    }
    apps
}

fn query(ext:&str,kind:ASSOCSTR)->Option<String> {
    let mut buf=vec![0u16;32768];
    let mut len=buf.len() as u32;
    let result=unsafe { AssocQueryStringW(ASSOCF_INIT_IGNOREUNKNOWN,kind,&HSTRING::from(ext),PCWSTR::null(),Some(PWSTR(buf.as_mut_ptr())),&mut len) };
    if result!=S_OK || len<2 { return None }
    String::from_utf16(buf.get(..len as usize-1)?).ok()
}

pub(super) fn association(ext:&str)->Option<String> {
    let exe=query(ext,ASSOCSTR_EXECUTABLE);
    if let Some(path)=&exe && Path::new(path).file_name().is_some_and(|n|n.eq_ignore_ascii_case("OpenWith.exe")) { return None }
    exe.or_else(||query(ext,ASSOCSTR_APPID))
}

pub(super) fn notepad(id:&str)->bool {
    Editor::identify(Path::new(id))==Some(Editor::Notepad) || id.to_ascii_lowercase().starts_with("microsoft.windowsnotepad_")
}

#[derive(Clone)]
pub(in crate::window) struct Choice {
    pub program:Program,
    pub name:String,
    pub icon:Option<(String,i32)>,
}

impl Choice {
    fn new(program:Program)->Self {
        let path=match &program {
            Program::Editor(e)=>e.executable(),
            Program::Exe(p)=>Some(p.clone()),
            Program::Handler { .. }=>None,
        };
        Self { name:program.name(),program,icon:path.map(|p|(p.display().to_string(),0)) }
    }
    pub fn bitmap(&self,gfx:&Gfx,scale:f32)->Option<ID2D1Bitmap1> {
        use windows::Win32::Graphics::Imaging::*;
        let (path,index)=self.icon.as_ref()?;
        unsafe {
            let factory:IWICImagingFactory=CoCreateInstance(&CLSID_WICImagingFactory,None,CLSCTX_INPROC_SERVER).ok()?;
            if path.starts_with("@{") {
                let mut buf=[0u16;2048];
                SHLoadIndirectString(&HSTRING::from(path),&mut buf,None).ok()?;
                let png=String::from_utf16(&buf[..buf.iter().position(|&c|c==0)?]).ok()?;
                if !Path::new(&png).is_absolute() || png.starts_with(r"\\") { return None }
                let decoder=factory.CreateDecoderFromFilename(&HSTRING::from(png),None,GENERIC_READ,WICDecodeMetadataCacheOnDemand).ok()?;
                let frame=decoder.GetFrame(0).ok()?;
                let image=WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA,&frame).ok()?;
                return gfx.dc.CreateBitmapFromWicBitmap(&image,None).ok()
            }
            if !Path::new(path).is_absolute() || path.starts_with(r"\\") { return None }
            let mut icon=HICON::default();
            SHDefExtractIconW(&HSTRING::from(path),*index,0,Some(&mut icon),None,(18.*scale).round() as u32).ok().ok()?;
            if icon.is_invalid() { return None }
            let image=factory.CreateBitmapFromHICON(icon);
            let _=DestroyIcon(icon);
            let converted=WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA,&image.ok()?).ok()?;
            gfx.dc.CreateBitmapFromWicBitmap(&converted,None).ok()
        }
    }
}

pub(super) fn system_index(choices:&[Choice],ext:&str,id:&str)->Option<usize> {
    choices.iter().position(|a|a.program.matches(id)).or_else(||{
        // 商店应用的关联是 AUMID，GetName 却可能返回显示名。
        let label=query(ext,ASSOCSTR_FRIENDLYAPPNAME)?;
        choices.iter().position(|a|a.name.eq_ignore_ascii_case(&label))
    })
}

pub(super) fn choices(ext:&str,restricted:bool,editors:&[Editor],custom:Option<&Program>,system:Option<&str>)->Vec<Choice> {
    let mut items:Vec<_>=editors.iter().map(|&e|Choice::new(Program::Editor(e))).collect();
    if items.is_empty() { items.push(Choice::new(Program::Editor(Editor::Notepad))); }
    if restricted { return items }
    if let Some(Program::Exe(p))=custom && p.is_file() && !items.iter().any(|a|a.program.matches(&p.to_string_lossy())) {
        items.push(Choice::new(Program::Exe(p.clone())));
    }
    if ext.is_empty() { return items }
    for (id,handler) in handlers(ext) {
        if items.iter().any(|a|a.program.matches(&id)) { continue }
        let name=unsafe { handler.GetUIName().ok().and_then(take_string) }.unwrap_or_else(||id.clone());
        let program=Program::Handler { id,name:name.clone() };
        if Program::read(&program.stored()).is_none() { continue }
        let mut raw=PWSTR::null();
        let mut index=0;
        unsafe { let _=handler.GetIconLocation(&mut raw,&mut index); }
        let icon=take_string(raw).map(|path|(path,index));
        items.push(Choice { program,name,icon });
    }
    if let Some(id)=system && system_index(&items,ext,id).is_none() {
        let path=Path::new(id);
        if executable(path) && path.is_file() {
            let mut app=Choice::new(Program::Exe(path.into()));
            if let Some(label)=query(ext,ASSOCSTR_FRIENDLYAPPNAME) { app.name=label; }
            items.push(app);
        }
    }
    items
}

pub(super) fn open_with(hwnd:HWND,path:&Path)->bool {
    if !safe(path) { return false }
    let file=HSTRING::from(path.as_os_str());
    let info=OPENASINFO { pcszFile:PCWSTR(file.as_ptr()),pcszClass:PCWSTR::null(),oaifInFlags:OAIF_EXEC|OAIF_HIDE_REGISTRATION };
    unsafe { SHOpenWithDialog(Some(hwnd),&info).err().is_none_or(|e|e.code()==ERROR_CANCELLED.to_hresult()) }
}

#[test]
fn native_associations_and_recommended_handlers_are_read_only() {
    unsafe { CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok().unwrap(); }
    let file=std::env::current_dir().unwrap().join("Cargo.toml");
    drop(file_data(&file).unwrap());
    let editors=installed();
    eprintln!("editors={editors:?}");
    for ext in [".md",".txt",".pdf",".rs",".png",".deckline-no-association-173953"] {
        let id=association(ext);
        let list=choices(ext,false,&editors,None,id.as_deref());
        let checked=id.as_ref().and_then(|id|system_index(&list,ext,id));
        if let Some(id)=&id && executable(Path::new(id)) && Path::new(id).is_file() {
            assert!(checked.is_some(),"{ext}");
        }
        eprintln!("{ext} default={:?} apps={:?}",checked.map(|i|&list[i].name),list.iter().map(|app|&app.name).collect::<Vec<_>>());
        for (i,app) in list.iter().enumerate() {
            assert_eq!(Program::read(&app.program.stored()).as_ref(),Some(&app.program));
            assert!(!list[..i].iter().any(|other|other.program==app.program));
        }
        if ext.starts_with(".deckline-") { assert!(id.is_none()); }
    }
    unsafe { CoUninitialize(); }
}

#[test]
fn editor_arguments_preserve_spaces_and_positions() {
    let file=Path::new(r"C:\two words\a b.md");
    let target=location(file,42,3);
    for (name,args) in [
        ("Code.exe",vec!["--goto",target.as_str()]),("CURSOR.EXE",vec!["--goto",&target]),("Windsurf.exe",vec!["--goto",&target]),
        ("Zed.exe",vec![&target]),("sublime_text.exe",vec![&target]),("notepad++.exe",vec!["-n42","-c3",file.to_str().unwrap()]),
        ("Typora.exe",vec![file.to_str().unwrap()]),
    ] {
        let exe=Path::new(r"C:\Program Files\test app").join(name);
        let command=editor_command(&exe,file,Some((42,3)));
        assert_eq!(command.get_program(),exe);
        assert_eq!(command.get_args().collect::<Vec<_>>(),args);
        assert_eq!(editor_command(&exe,file,None).get_args().collect::<Vec<_>>(),[file.as_os_str()]);
    }
}
