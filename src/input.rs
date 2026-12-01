//! 改名用的输入框：另起一个只有一个系统输入框的小进程（本程序带 `--input` 启动），盖在要改的文字上，看起来就是原地编辑。
//! 主程序为了省内存关掉了输入法（见 `main`），输入中文又要输入法，所以输入框放在另一个进程里：改完它就退出，输入法占的内存随之还回去。
//! 回车交回改好的文字，Esc 取消（Alt+F4 等关掉窗口也算取消），点到别处（输入框失去激活）也算改好。
//! 主程序这头（`ask`）启动它、在后台线程里等它退出后读回结果；它那头（`run`）建窗口、跑消息循环，把结果写到标准输出。

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::theme::FONT_DISPLAY;

/// 启动输入框进程用的命令行开关
pub const ARG: &str = "--input";
/// 输入框最多让用户打几个字（原来的名字比这长时照样整个放进去）
const MAX_CHARS: usize = 40;
/// 输入框一行的高是字号的几倍
const LINE_SPACING: f32 = 1.4;
/// 输入框里文字左右至少空几像素（再小的字号也留这么多）
const MIN_INSET: i32 = 4;
/// 输入框失去激活时投递给自己的消息：算改好
const WM_APP_COMMIT: u32 = WM_APP + 1;
/// 单行输入框的样式和消息（`windows` 里它们所在的特性没有开，这里自己写）
const ES_AUTOHSCROLL: u32 = 0x0080;
const EM_SETSEL: u32 = 0x00B1;
const EM_LIMITTEXT: u32 = 0x00C5;

/// 要一个输入框：盖在哪（屏幕像素，左、上、宽、高），字多大（像素），底色、字色、边框色（0xRRGGBB），原来的文字
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub rect: (i32, i32, i32, i32),
    pub font_px: i32,
    pub colors: [u32; 3],
    pub text: String,
}

impl Request {
    /// 写成输入框进程的命令行参数（`ARG` 之后的部分）
    pub fn to_args(&self) -> Vec<String> {
        let (l, t, w, h) = self.rect;
        let [bg, fg, border] = self.colors;
        let mut args: Vec<String> = [l, t, w, h, self.font_px].iter().map(|v| v.to_string()).collect();
        args.extend([bg, fg, border].iter().map(|c| format!("{c:06x}")));
        args.push(self.text.clone());
        args
    }

    /// 从命令行参数（`ARG` 之后的部分）读回来；缺了或认不出时为空
    pub fn from_args(args: &[String]) -> Option<Request> {
        let [l, t, w, h, font, bg, fg, border, text] = args else { return None };
        let num = |s: &String| s.parse::<i32>().ok();
        let color = |s: &String| u32::from_str_radix(s, 16).ok().filter(|c| *c <= 0xFF_FFFF);
        Some(Request { rect: (num(l)?, num(t)?, num(w)?, num(h)?), font_px: num(font)?, colors: [color(bg)?, color(fg)?, color(border)?], text: text.clone() })
    }
}

/// 输入框结束后要做的事：拿到改好的文字（取消、出错时为空）
pub type Done = Box<dyn FnOnce(Option<String>) + Send>;

/// 主程序这头：带上位置、颜色和原来的文字启动输入框进程，在后台线程里等它退出，把结果交给 `done`。
/// 启动不了时返回假，`done` 不会被调用
pub fn ask(req: &Request, done: Done) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let child = Command::new(exe).arg(ARG).args(req.to_args()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let Ok(child) = child else { return false };
    // 本程序在前台：允许输入框进程把自己的窗口切到前台
    unsafe {
        let _ = AllowSetForegroundWindow(child.id());
    }
    std::thread::spawn(move || {
        let text = child.wait_with_output().ok().filter(|out| out.status.success()).map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
        done(text);
    });
    true
}

/// 输入框进程里窗口过程要用的：底色画刷、边框画刷、底色、字色
struct Paint {
    bg_brush: isize,
    border_brush: isize,
    bg: COLORREF,
    fg: COLORREF,
}

static PAINT: OnceLock<Paint> = OnceLock::new();

/// 0xRRGGBB 换成系统的颜色值（0x00BBGGRR）
fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF))
}

/// 外框窗口：画底色和一圈 1 像素的边框；输入框要颜色时给底色和字色；失去激活时投递「改好」。
/// 被关掉（Alt+F4 等）时窗口随之销毁，消息循环收到退出消息，算取消
unsafe extern "system" fn frame_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(paint) = PAINT.get() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        match msg {
            WM_CTLCOLOREDIT => {
                let dc = HDC(wp.0 as _);
                SetTextColor(dc, paint.fg);
                SetBkColor(dc, paint.bg);
                LRESULT(paint.bg_brush)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                FillRect(dc, &rc, HBRUSH(paint.bg_brush as _));
                FrameRect(dc, &rc, HBRUSH(paint.border_brush as _));
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                let _ = PostMessageW(Some(hwnd), WM_APP_COMMIT, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(1);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// 输入框进程这头：照命令行参数（`ARG` 之后的部分）盖一个输入框，等用户改完。改好时把文字写到标准输出、返回 0；取消、参数不对时返回 1
pub fn run(args: &[String]) -> i32 {
    let Some(req) = Request::from_args(args) else { return 1 };
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let Some((frame, edit)) = open(&req) else { return 1 };
        let _ = ShowWindow(frame, SW_SHOW);
        let _ = SetForegroundWindow(frame);
        let _ = SetFocus(Some(edit));
        let Some(typed) = pump(frame, edit) else { return 1 };
        let mut out = std::io::stdout();
        if out.write_all(typed.as_bytes()).and_then(|()| out.flush()).is_err() {
            return 1;
        }
        0
    }
}

/// 建好外框和里面的输入框（还不显示）：照 `req` 摆好位置、配好颜色和字体，放进原来的文字并全选。建不了时为空
fn open(req: &Request) -> Option<(HWND, HWND)> {
    let [bg, fg, border] = req.colors.map(colorref);
    unsafe {
        let _ = PAINT.set(Paint { bg_brush: CreateSolidBrush(bg).0 as isize, border_brush: CreateSolidBrush(border).0 as isize, bg, fg });
        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = w!("DecklineInput");
        let wc = WNDCLASSW { lpfnWndProc: Some(frame_proc), lpszClassName: class, hInstance: instance, hCursor: LoadCursorW(None, IDC_IBEAM).unwrap_or_default(), ..Default::default() };
        RegisterClassW(&wc);
        let (l, t, w, h) = req.rect;
        // 工具窗口：任务栏上没有按钮；置顶，盖在 Deckline 上面
        let frame = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, class, w!("Deckline"), WS_POPUP, l, t, w, h, None, None, Some(instance), None).ok()?;
        // 输入框在外框里垂直居中，左右留出和分组名一样的空
        let line = (req.font_px as f32 * LINE_SPACING).ceil() as i32;
        let pad = (h - line).max(0) / 2;
        let inset = (req.font_px / 2).max(MIN_INSET);
        let style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | ES_AUTOHSCROLL);
        let edit = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), PCWSTR::null(), style, inset, pad, w - 2 * inset, line, Some(frame), None, Some(instance), None).ok()?;
        let face: Vec<u16> = FONT_DISPLAY.encode_utf16().chain([0]).collect();
        let font = CreateFontW(-req.font_px, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32, PCWSTR(face.as_ptr()));
        SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        SendMessageW(edit, EM_LIMITTEXT, Some(WPARAM(MAX_CHARS)), None);
        let text: Vec<u16> = req.text.encode_utf16().chain([0]).collect();
        let _ = SetWindowTextW(edit, PCWSTR(text.as_ptr()));
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        Some((frame, edit))
    }
}

/// 跑输入框的消息循环，等用户改完：回车或点到别处时给出输入框里的全部文字；Esc、窗口被关掉时为空。
/// 回车、Esc 在交给输入框之前截下（单行输入框收到它们会响一声）；失去激活时外框投递「改好」；窗口被关掉时收到退出消息，循环结束
fn pump(frame: HWND, edit: HWND) -> Option<String> {
    let mut committed = false;
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let key = msg.wParam.0 as u16;
            match msg.message {
                WM_KEYDOWN if key == VK_RETURN.0 => {
                    committed = true;
                    break;
                }
                WM_KEYDOWN if key == VK_ESCAPE.0 => break,
                WM_CHAR if key == 0x0D || key == 0x1B => continue,
                // 窗口被关掉时失去激活也会投递这一条：窗口已经不在，算取消
                WM_APP_COMMIT => {
                    committed = IsWindow(Some(frame)).as_bool();
                    break;
                }
                _ => {}
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !committed {
            return None;
        }
        let mut buf = vec![0u16; GetWindowTextLengthW(edit).max(0) as usize + 1];
        let n = GetWindowTextW(edit, &mut buf).max(0) as usize;
        Some(String::from_utf16_lossy(&buf[..n]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_goes_through_the_command_line_and_comes_back_the_same() {
        let req = Request { rect: (-1200, 340, 260, 26), font_px: 20, colors: [0x19202C, 0xE8EDF4, 0x52BEDE], text: "游戏项目 \"新\" | x".into() };
        assert_eq!(Request::from_args(&req.to_args()), Some(req.clone()));
        assert_eq!(req.to_args()[5..8], ["19202c", "e8edf4", "52bede"]);
        // 缺参数、数字或颜色认不出：不开输入框
        let args = req.to_args();
        assert_eq!(Request::from_args(&args[..8]), None);
        let mut bad = args.clone();
        bad[4] = "big".into();
        assert_eq!(Request::from_args(&bad), None);
        let mut bad = args;
        bad[6] = "1000000".into();
        assert_eq!(Request::from_args(&bad), None);
    }

    /// 一个摆在所有显示器之外的输入框请求，里面原来是 `text`
    fn offscreen(text: &str) -> Request {
        Request { rect: (-30_000, -30_000, 260, 26), font_px: 13, colors: [0x19202C, 0xE8EDF4, 0x52BEDE], text: text.into() }
    }

    #[test]
    fn closing_the_box_window_counts_as_cancel() {
        // 窗口不显示，不抢焦点；像 Alt+F4 那样关掉外框
        let (frame, edit) = open(&offscreen("游戏项目")).expect("建不了输入框");
        unsafe {
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
        }
        assert_eq!(pump(frame, edit), None);
        assert!(!unsafe { IsWindow(Some(frame)) }.as_bool(), "外框还在");
    }

    #[test]
    fn enter_gives_back_the_whole_text_even_past_the_typing_limit() {
        // 手改设置写进去的长名字：比能打的字数长，回车照样整个交回
        let long: String = "长".repeat(MAX_CHARS + 20);
        let (frame, edit) = open(&offscreen(&long)).expect("建不了输入框");
        unsafe {
            PostMessageW(Some(edit), WM_KEYDOWN, WPARAM(VK_RETURN.0 as usize), LPARAM(0)).unwrap();
        }
        assert_eq!(pump(frame, edit), Some(long));
        unsafe {
            let _ = DestroyWindow(frame);
        }
    }

    #[test]
    fn colors_are_written_the_way_the_system_wants_them() {
        assert_eq!(colorref(0x112233), COLORREF(0x332211));
    }
}
