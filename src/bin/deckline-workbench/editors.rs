//! 检测本机正在运行的 VS Code / Cursor 窗口并记住其程序路径，供工作台用编辑器打开文件或目录。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::json::Json;

/// VS Code、Cursor 以及其他 Electron 程序的顶层窗口类名
pub const ELECTRON_CLASS: &str = "Chrome_WidgetWin_1";

/// 能管的编辑器：VS Code（默认打开编辑器的默认值）和 Cursor
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Editor {
    #[default]
    Code,
    Cursor,
}

impl Editor {
    /// 全部编辑器
    pub const ALL: [Editor; 2] = [Editor::Code, Editor::Cursor];

    /// 程序文件名（小写）
    fn exe_name(self) -> &'static str {
        match self {
            Editor::Code => "code.exe",
            Editor::Cursor => "cursor.exe",
        }
    }

    /// 窗口标题里的程序名
    fn app_name(self) -> &'static str {
        match self {
            Editor::Code => "Visual Studio Code",
            Editor::Cursor => "Cursor",
        }
    }

    /// 没见过它运行时去默认安装位置找：用户安装在前，全机安装在后
    fn default_exes(self) -> [PathBuf; 2] {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Programs");
        let pf = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default());
        match self {
            Editor::Code => [local.join("Microsoft VS Code\\Code.exe"), pf.join("Microsoft VS Code\\Code.exe")],
            Editor::Cursor => [local.join("cursor\\Cursor.exe"), pf.join("Cursor\\Cursor.exe")],
        }
    }

    /// 编辑器记已打开文件夹的 storage.json
    fn storage(self) -> PathBuf {
        let dir = match self {
            Editor::Code => "Code",
            Editor::Cursor => "Cursor",
        };
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(dir).join("User\\globalStorage\\storage.json")
    }
}

/// 一个编辑器窗口
#[derive(Clone, PartialEq, Debug)]
pub struct Win {
    pub editor: Editor,
}

/// 扫描编辑器窗口，记住扫过的东西：进程是哪个编辑器、编辑器的程序在哪、storage.json 里的文件夹
#[derive(Default)]
pub struct Scanner {
    /// 进程号 → 是哪个编辑器（为空 = 别的程序）
    procs: HashMap<u32, Option<Editor>>,
    /// 见过在运行的编辑器的程序路径
    exes: HashMap<Editor, PathBuf>,
    /// storage.json 的修改时间，和其中的文件夹名 → 路径
    stored: HashMap<Editor, (Option<SystemTime>, HashMap<String, PathBuf>)>,
}

/// 窗口的类名
fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// 窗口是不是 Electron 的顶层窗口（窗口事件来时先用它筛掉别的程序）
pub fn electron(h: HWND) -> bool {
    class_name(h) == ELECTRON_CLASS
}

/// 窗口所属的进程号
fn pid_of(h: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

/// 进程是哪个编辑器，和它的程序路径
fn editor_of(pid: u32) -> Option<(Editor, PathBuf)> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        let path = String::from_utf16_lossy(&buf[..n as usize]);
        let file = path.rsplit('\\').next().unwrap_or_default().to_lowercase();
        let ed = Editor::ALL.into_iter().find(|e| ok && e.exe_name() == file)?;
        Some((ed, PathBuf::from(path)))
    }
}

/// 可见、无所有者、带标题的 Electron 顶层窗口，按 z 序从前到后：(进程号, 标题)
fn electron_windows() -> Vec<(u32, String)> {
    unsafe extern "system" fn each(w: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(lp.0 as *mut Vec<(u32, String)>);
            if IsWindowVisible(w).as_bool() && GetWindow(w, GW_OWNER).is_err() && electron(w) {
                let mut buf = [0u16; 512];
                let n = GetWindowTextW(w, &mut buf) as usize;
                if n > 0 {
                    out.push((pid_of(w), String::from_utf16_lossy(&buf[..n])));
                }
            }
            TRUE
        }
    }
    let mut out = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

/// 标题里的文件夹名。默认标题是「文件 - 文件夹 - [配置名 -] 程序名」，Cursor 还会在程序名后面再接一段；
/// 从程序名往前找第一个认得的文件夹名，都不认得就取程序名前一段
fn root_name<'a>(title: &'a str, app: &str, known: &dyn Fn(&str) -> bool) -> Option<&'a str> {
    let parts: Vec<&str> = title.split(" - ").collect();
    let i = parts.iter().rposition(|p| *p == app)?;
    parts[..i].iter().rev().find(|p| known(p)).or(parts[..i].last()).copied()
}

/// `file:///c%3A/WorkFile/x` → `c:/WorkFile/x`；不是本地文件（远程、WSL）为空
fn uri_path(uri: &str) -> Option<PathBuf> {
    let s = uri.strip_prefix("file:///")?.as_bytes();
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let hex = s.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (s[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).trim_end_matches('/')))
}

/// storage.json 里记着的文件夹：文件夹名 → 路径。依次是最近激活的窗口、关闭时还开着的窗口、有备份的文件夹、
/// 打开过的全部文件夹（编辑器运行中只有最后这项随打开文件夹及时更新）；同名的只认最先出现的
fn load_folders(text: &str) -> HashMap<String, PathBuf> {
    let mut m = HashMap::new();
    let Some(j) = Json::parse(text.trim_start_matches('\u{feff}')) else { return m };
    let ws = j.get("windowsState");
    let opened = ws.get("openedWindows").arr().iter().chain([ws.get("lastActiveWindow")]).filter_map(|w| w.get("folder").str());
    let backups = j.get("backupWorkspaces").get("folders").arr().iter().filter_map(|f| f.get("folderUri").str());
    let mut seen: Vec<&str> = match j.get("profileAssociations").get("workspaces") {
        Json::Obj(o) => o.keys().map(String::as_str).collect(),
        _ => Vec::new(),
    };
    // 对象里没有先后：排一下，同名时每次认的是同一个
    seen.sort_unstable();
    for p in opened.chain(backups).chain(seen).filter_map(uri_path) {
        if let Some(n) = p.file_name() {
            m.entry(n.to_string_lossy().into_owned()).or_insert(p);
        }
    }
    m
}

impl Scanner {
    /// 编辑器 `ed` 的 storage.json 里的文件夹；`stat` 为真时先看文件变了没有，变了重读（每次扫描每个编辑器看一次）
    fn folders(&mut self, ed: Editor, stat: bool) -> &HashMap<String, PathBuf> {
        let e = self.stored.entry(ed).or_default();
        if stat {
            let file = ed.storage();
            let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
            if e.0 != mtime || mtime.is_none() {
                *e = (mtime, load_folders(&std::fs::read_to_string(&file).unwrap_or_default()));
            }
        }
        &e.1
    }

    /// 进程 `pid` 是哪个编辑器：问过一次就记住；是编辑器时记下它的程序路径
    fn editor(&mut self, pid: u32) -> Option<Editor> {
        if let Some(e) = self.procs.get(&pid) {
            return *e;
        }
        if self.procs.len() > 512 {
            self.procs.clear();
        }
        let e = editor_of(pid).map(|(e, exe)| {
            self.exes.insert(e, exe);
            e
        });
        self.procs.insert(pid, e);
        e
    }

    /// 本机所有编辑器窗口，按 z 序从前到后
    pub fn scan(&mut self, dirs: &HashMap<String, PathBuf>) -> Vec<Win> {
        let mut out = Vec::new();
        let mut statted = Vec::new();
        for (pid, title) in electron_windows() {
            let Some(ed) = self.editor(pid) else { continue };
            let stat = !statted.contains(&ed);
            if stat {
                statted.push(ed);
            }
            let folders = self.folders(ed, stat);
            if root_name(&title, ed.app_name(), &|n| dirs.contains_key(n) || folders.contains_key(n)).is_none() {
                continue;
            }
            out.push(Win { editor: ed });
        }
        out
    }

    pub fn launch_at(&self, ed: Editor, path: &Path, at: Option<(u32, u32)>) -> bool {
        let exe = self.exes.get(&ed).cloned().into_iter().chain(ed.default_exes()).find(|p| p.exists());
        let Some(exe) = exe else { return false };
        // 新窗口由编辑器的进程开：让它能拿到前台
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        let mut command = std::process::Command::new(exe);
        if let Some((line, column)) = at {
            let mut target = path.as_os_str().to_os_string();
            target.push(format!(":{line}:{column}"));
            command.arg("--goto").arg(target);
        } else {
            command.arg(path);
        }
        command.spawn().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_name_is_the_known_part_before_the_program_name_or_else_the_part_right_before_it() {
        let known = |n: &str| n == "web-app";
        let none = |_: &str| false;
        assert_eq!(root_name("main.rs (Working Tree) (main.rs) - web-app - Cursor - Edit", "Cursor", &none), Some("web-app"));
        assert_eq!(root_name("● a - b.ts - web-app - Work - Visual Studio Code", "Visual Studio Code", &known), Some("web-app"));
        assert_eq!(root_name("repo - Visual Studio Code", "Visual Studio Code", &none), Some("repo"));
        assert_eq!(root_name("Visual Studio Code", "Visual Studio Code", &none), None);
        assert_eq!(root_name("Cursor Settings - Google Chrome", "Cursor", &none), None);
    }

    #[test]
    fn storage_json_gives_local_folders_by_name_and_the_earlier_list_wins_on_a_clash() {
        assert_eq!(uri_path("file:///c%3A/WorkFile/%E4%B8%AD%E6%96%87/"), Some(PathBuf::from("c:/WorkFile/中文")));
        assert_eq!(uri_path("vscode-remote://ssh-remote%2Bhost/x"), None);
        let m = load_folders(
            r#"{"windowsState":{"lastActiveWindow":{"folder":"file:///c%3A/a/repo"},"openedWindows":[{"folder":"file:///d%3A/repo"},{"workspaceIdentifier":{}}]},
                "backupWorkspaces":{"folders":[{"folderUri":"file:///c%3A/b"}]},
                "profileAssociations":{"workspaces":{"file:///c%3A/x/new":"__default__profile__","file:///c%3A/x/b":"p"}}}"#,
        );
        assert_eq!(m.get("repo"), Some(&PathBuf::from("d:/repo")));
        assert_eq!(m.get("b"), Some(&PathBuf::from("c:/b")));
        assert_eq!(m.get("new"), Some(&PathBuf::from("c:/x/new")));
    }
}
