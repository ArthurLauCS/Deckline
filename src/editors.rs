//! 本机打开着的 VS Code / Cursor 窗口：每个窗口是哪个编辑器、打开的哪个目录、在哪个分支、是不是所有编辑器窗口里最前面的那个；
//! 以及安全关闭一个窗口（投递 `WM_CLOSE`，未保存的由编辑器自己问）、用编辑器打开一个目录。
//! 目录从窗口标题里的文件夹名认：先认 Orca 工作树的目录名（由调用方给），认不出再查编辑器自己的 storage.json；
//! 分支直接读 `.git/HEAD`（不起 git 进程）。何时重扫由窗口事件决定（见 `main`），这里只扫。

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
    /// 全部编辑器，详情抽屉按这个顺序列没开的
    pub const ALL: [Editor; 2] = [Editor::Code, Editor::Cursor];

    /// 设置文件里的写法
    pub fn key(self) -> &'static str {
        match self {
            Editor::Code => "code",
            Editor::Cursor => "cursor",
        }
    }

    /// 全名（设置、详情抽屉里）
    pub fn label(self) -> &'static str {
        match self {
            Editor::Code => "VS Code",
            Editor::Cursor => "Cursor",
        }
    }

    /// 行里控件上的简称
    pub fn short(self) -> &'static str {
        match self {
            Editor::Code => "Code",
            Editor::Cursor => "Cursor",
        }
    }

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
    pub hwnd: isize,
    pub editor: Editor,
    /// 窗口标题里的文件夹名
    pub name: String,
    /// 打开的目录；查不到（远程、WSL 窗口等）为空
    pub path: Option<PathBuf>,
    /// 分支；不是 Git 仓库或查不到目录时为空，游离头时是提交号前 7 位
    pub branch: String,
    /// 所有编辑器窗口里最前面（最近用过）的那个
    pub active: bool,
}

/// 扫描编辑器窗口，记住扫过的东西：进程是哪个编辑器、编辑器的程序在哪、storage.json 里的文件夹、目录所在仓库的 HEAD
#[derive(Default)]
pub struct Scanner {
    /// 进程号 → 是哪个编辑器（为空 = 别的程序）
    procs: HashMap<u32, Option<Editor>>,
    /// 见过在运行的编辑器的程序路径
    exes: HashMap<Editor, PathBuf>,
    /// storage.json 的修改时间，和其中的文件夹名 → 路径
    stored: HashMap<Editor, (Option<SystemTime>, HashMap<String, PathBuf>)>,
    /// 目录 → 它所在仓库的 HEAD 文件；只记找到了的（不是仓库的不记，git init 之后认得出）
    heads: HashMap<PathBuf, PathBuf>,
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

/// 可见、无所有者、带标题的 Electron 顶层窗口，按 z 序从前到后：(窗口, 进程号, 标题)
fn electron_windows() -> Vec<(HWND, u32, String)> {
    unsafe extern "system" fn each(w: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(lp.0 as *mut Vec<(HWND, u32, String)>);
            if IsWindowVisible(w).as_bool() && GetWindow(w, GW_OWNER).is_err() && electron(w) {
                let mut buf = [0u16; 512];
                let n = GetWindowTextW(w, &mut buf) as usize;
                if n > 0 {
                    out.push((w, pid_of(w), String::from_utf16_lossy(&buf[..n])));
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

/// 目录所在仓库的 HEAD 文件；往上找 .git，打开的是仓库里的子目录也行。工作树的 .git 是文件，指向主仓库里它的那份
fn head_file(dir: &Path) -> Option<PathBuf> {
    let root = dir.ancestors().find(|d| d.join(".git").exists())?;
    let dot = root.join(".git");
    let gitdir = if dot.is_dir() {
        dot
    } else {
        let s = std::fs::read_to_string(&dot).ok()?;
        let g = PathBuf::from(s.trim().strip_prefix("gitdir:")?.trim());
        if g.is_relative() { root.join(g) } else { g }
    };
    Some(gitdir.join("HEAD"))
}

/// 当前分支；游离头时是提交号前 7 位
fn branch(head: &Path) -> String {
    let s = std::fs::read_to_string(head).unwrap_or_default();
    let s = s.trim();
    s.strip_prefix("ref: refs/heads/").map_or_else(|| s.chars().take(7).collect(), str::to_string)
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

    /// 目录的分支（见 `branch`）；不是仓库为空。仓库位置找到一次就记住，之后每次只读 HEAD
    fn branch_of(&mut self, dir: &Path) -> String {
        if self.heads.len() > 256 {
            self.heads.clear();
        }
        let head = self.heads.get(dir).cloned().or_else(|| head_file(dir));
        let Some(head) = head else { return String::new() };
        self.heads.insert(dir.to_path_buf(), head.clone());
        branch(&head)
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

    /// 窗口 `hwnd` 现在还是一个编辑器窗口（点下去之前核对：窗口关了之后句柄可能被别的程序的窗口用上）
    pub fn is_editor(&mut self, hwnd: isize) -> bool {
        let h = HWND(hwnd as _);
        let alive = unsafe { IsWindow(Some(h)).as_bool() };
        alive && electron(h) && self.editor(pid_of(h)).is_some()
    }

    /// 本机所有编辑器窗口，按 z 序从前到后。`dirs` 是 Orca 工作树的目录名 → 目录（同名的已去掉），认标题里的文件夹名时先查它
    pub fn scan(&mut self, dirs: &HashMap<String, PathBuf>) -> Vec<Win> {
        let mut out = Vec::new();
        let mut statted = Vec::new();
        for (w, pid, title) in electron_windows() {
            let Some(ed) = self.editor(pid) else { continue };
            let stat = !statted.contains(&ed);
            if stat {
                statted.push(ed);
            }
            let folders = self.folders(ed, stat);
            let Some(name) = root_name(&title, ed.app_name(), &|n| dirs.contains_key(n) || folders.contains_key(n)) else { continue };
            let path = dirs.get(name).or_else(|| folders.get(name)).cloned();
            let name = name.to_string();
            let branch = path.as_deref().map_or_else(String::new, |p| self.branch_of(p));
            out.push(Win { hwnd: w.0 as isize, editor: ed, name, path, branch, active: out.is_empty() });
        }
        out
    }

    /// 用编辑器 `ed` 打开目录 `dir`：编辑器已在运行时它把请求转给运行中的那个、开一个新窗口（这个目录已开着时切到那个窗口）。
    /// 程序先用见过在运行的，再去默认安装位置找；找不到或起不来返回假
    pub fn launch(&self, ed: Editor, dir: &Path) -> bool {
        self.launch_at(ed, dir, None)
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

/// 安全关闭编辑器窗口：投递关闭消息，和点窗口右上角的关闭一样，有未保存的更改时由编辑器自己问，不结束进程
pub fn close(hwnd: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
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

    #[test]
    fn the_branch_comes_from_head_also_inside_a_subfolder_and_a_linked_worktree() {
        let t = std::env::temp_dir().join(format!("deckline-editors-{}", std::process::id()));
        let main = t.join("main-repo");
        std::fs::create_dir_all(main.join(".git/worktrees/wt1")).unwrap();
        std::fs::create_dir_all(main.join("sub/dir")).unwrap();
        std::fs::create_dir_all(t.join("wt1")).unwrap();
        std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/feat_x\n").unwrap();
        std::fs::write(main.join(".git/worktrees/wt1/HEAD"), "0123456789abcdef\n").unwrap();
        std::fs::write(t.join("wt1/.git"), format!("gitdir: {}\n", main.join(".git/worktrees/wt1").display())).unwrap();
        let mut s = Scanner::default();
        assert_eq!(s.branch_of(&main.join("sub/dir")), "feat_x");
        assert_eq!(s.branch_of(&t.join("wt1")), "0123456");
        assert_eq!(s.branch_of(&t), "");
        std::fs::remove_dir_all(&t).unwrap();
    }
}
