//! 通用对话栏的输入区：和改名的输入框一样另起一个小进程（本程序带 `--compose` 启动），盖在对话栏上，输入中文用的输入法只进这个进程。
//! 里面是一张小表单：选代理（Claude / AGY）、要说的话、新工作树的名称（文件夹项目没有），和取消、轻量聊天、开启工作树三个按钮。
//! 回车是轻量聊天（光标在名称里时是开启工作树），Ctrl+回车是开启工作树，Tab 在两个输入框之间切换，Esc 是取消；
//! 点到别处（表单失去激活）时把没发出去的内容作为草稿交回，下次打开接着写。选中的代理正在运行或待确认时不能轻量聊天。
//! 主程序这头（`ask`）启动它、在后台线程里等它退出后读回结果；它那头（`run`）建窗口、跑消息循环，把结果写成一行 JSON 到标准输出。

use std::cell::{Cell, RefCell};
use std::io::Write;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::config::{set_lang, tr};
use crate::input::{EM_LIMITTEXT, EM_SETSEL, ES_AUTOHSCROLL, colorref, spawn, text_of};
use crate::json::{Json, quote};
use crate::model::{AgentKind, agent_id};
use crate::theme::FONT_UI;

/// 启动输入区进程用的命令行开关
pub const ARG: &str = "--compose";
/// 输入区的高（DIP）：Git 项目三行（话、名称、按钮），文件夹项目两行
pub const H_GIT: f32 = 118.0;
pub const H_FOLDER: f32 = 84.0;
/// 表单的排法（DIP）：四周内边距、一行的高、行间距、代理按钮的宽、按钮之间的间距、按钮里文字的左右空、名称标签的宽、
/// 输入框里文字的左右空、圆角、字号、输入框一行的高是字号的几倍
const PAD: f32 = 10.0;
const LINE: f32 = 28.0;
const GAP: f32 = 6.0;
const AGENT_W: f32 = 64.0;
const BTN_GAP: f32 = 6.0;
const BTN_PAD: f32 = 11.0;
const LABEL_W: f32 = 44.0;
const INSET: f32 = 8.0;
const RADIUS: f32 = 10.0;
const FONT: f32 = 12.0;
const LINE_SPACING: f32 = 1.45;
/// 话和名称最多打几个字
const MAX_TEXT: usize = 2000;
const MAX_NAME: usize = 40;
/// 按钮按下、表单失去激活时投递给自己的消息：wParam 是动作
const WM_APP_ACT: u32 = WM_APP + 1;
/// 控件的样式和消息（`windows` 里它们所在的特性没有开，这里自己写；输入框的几个在 `input`）
const BS_OWNERDRAW: u32 = 0x000B;
const SS_CENTERIMAGE: u32 = 0x0200;
const SS_ENDELLIPSIS: u32 = 0x4000;
const ODS_SELECTED: u32 = 0x0001;
const ODS_DISABLED: u32 = 0x0004;
const BN_CLICKED: u32 = 0;
/// 输入框拿到了焦点（随 WM_COMMAND 送给外框）
const EN_SETFOCUS: u32 = 0x0100;

/// 自绘按钮要画时随 WM_DRAWITEM 送来的说明（系统的 DRAWITEMSTRUCT；`windows` 里它所在的特性没有开，这里自己写）
#[repr(C)]
struct DrawItem {
    ctl_type: u32,
    ctl_id: u32,
    item_id: u32,
    item_action: u32,
    item_state: u32,
    hwnd_item: HWND,
    hdc: HDC,
    rc_item: RECT,
    item_data: usize,
}

/// 表单里的动作（也是按钮的控件编号）
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Claude = 1,
    Agy = 2,
    Cancel = 3,
    Chat = 4,
    Tree = 5,
    /// 失去激活：交回草稿
    Away = 6,
}

impl Act {
    fn from(n: usize) -> Option<Act> {
        [Act::Claude, Act::Agy, Act::Cancel, Act::Chat, Act::Tree, Act::Away].into_iter().find(|a| *a as usize == n)
    }
}

/// 要一个输入区：盖在哪（屏幕像素，左、上、宽、高），一 DIP 合几个像素，底色、字色、边框色、强调色、弱化字色、输入框底色（0xRRGGBB），
/// 界面用不用英文，是不是文件夹项目，先选哪个代理（`claude` / `antigravity`），哪几个代理这时不能轻量聊天，上次没发出去的名称和话
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub rect: (i32, i32, i32, i32),
    pub scale: f32,
    pub colors: [u32; 6],
    pub en: bool,
    pub folder: bool,
    pub agent: String,
    pub busy: Vec<String>,
    pub name: String,
    pub text: String,
}

impl Request {
    /// 写成输入区进程的命令行参数（`ARG` 之后的部分）
    pub fn to_args(&self) -> Vec<String> {
        let (l, t, w, h) = self.rect;
        let mut args: Vec<String> = [l, t, w, h].iter().map(|v| v.to_string()).collect();
        args.push(self.scale.to_string());
        args.extend(self.colors.iter().map(|c| format!("{c:06x}")));
        args.push(if self.en { "en" } else { "zh" }.into());
        args.push(if self.folder { "folder" } else { "git" }.into());
        args.push(self.agent.clone());
        args.push(self.busy.join(","));
        args.push(self.name.clone());
        args.push(self.text.clone());
        args
    }

    /// 从命令行参数（`ARG` 之后的部分）读回来；缺了或认不出时为空
    pub fn from_args(args: &[String]) -> Option<Request> {
        let [l, t, w, h, scale, c0, c1, c2, c3, c4, c5, lang, kind, agent, busy, name, text] = args else { return None };
        let num = |s: &String| s.parse::<i32>().ok();
        let color = |s: &String| u32::from_str_radix(s, 16).ok().filter(|c| *c <= 0xFF_FFFF);
        let pick = |s: &String, yes: &str, no: &str| (s == yes || s == no).then(|| s == yes);
        Some(Request {
            rect: (num(l)?, num(t)?, num(w)?, num(h)?),
            scale: scale.parse::<f32>().ok().filter(|s| s.is_finite() && *s > 0.0)?,
            colors: [color(c0)?, color(c1)?, color(c2)?, color(c3)?, color(c4)?, color(c5)?],
            en: pick(lang, "en", "zh")?,
            folder: pick(kind, "folder", "git")?,
            agent: agent.clone(),
            busy: busy.split(',').filter(|s| !s.is_empty()).map(String::from).collect(),
            name: name.clone(),
            text: text.clone(),
        })
    }
}

/// 输入区交回的结果
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// 轻量聊天：选的代理和要说的话
    Chat { agent: String, text: String },
    /// 开启工作树：选的代理、名称和任务
    Tree { agent: String, name: String, text: String },
    /// 点到了别处：没发出去的内容，下次接着写
    Draft(Draft),
}

/// 没发出去的内容：选的代理、名称和话
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub agent: String,
    pub name: String,
    pub text: String,
}

impl Outcome {
    /// 写成一行 JSON
    fn to_json(&self) -> String {
        let (act, agent, name, text) = match self {
            Outcome::Chat { agent, text } => ("chat", agent, "", text),
            Outcome::Tree { agent, name, text } => ("tree", agent, name.as_str(), text),
            Outcome::Draft(Draft { agent, name, text }) => ("draft", agent, name.as_str(), text),
        };
        format!("{{\"act\":{},\"agent\":{},\"name\":{},\"text\":{}}}", quote(act), quote(agent), quote(name), quote(text))
    }

    /// 从输入区写出的那行 JSON 读回来；认不出时为空
    fn from_json(s: &str) -> Option<Outcome> {
        let j = Json::parse(s.trim())?;
        let field = |k: &str| j.get(k).str().map(String::from);
        let (agent, name, text) = (field("agent")?, field("name")?, field("text")?);
        match j.get("act").str()? {
            "chat" => Some(Outcome::Chat { agent, text }),
            "tree" => Some(Outcome::Tree { agent, name, text }),
            "draft" => Some(Outcome::Draft(Draft { agent, name, text })),
            _ => None,
        }
    }
}

/// 输入区结束后要做的事：拿到结果（Esc 取消、出错时为空）
pub type Done = Box<dyn FnOnce(Option<Outcome>) + Send>;

/// 主程序这头：带上位置、颜色和草稿启动输入区进程，在后台线程里等它退出，把结果交给 `done`。启动不了时返回假，`done` 不会被调用
pub fn ask(req: &Request, done: Done) -> bool {
    let Some(child) = spawn(ARG, req.to_args()) else { return false };
    std::thread::spawn(move || {
        let out = child.wait_with_output().ok().filter(|out| out.status.success());
        done(out.and_then(|out| Outcome::from_json(&String::from_utf8_lossy(&out.stdout))));
    });
    true
}

/// 输入区进程里窗口过程要用的：各种颜色和画刷、字体、各控件，和此刻选中的代理
struct Form {
    colors: [COLORREF; 6],
    brushes: [HBRUSH; 6],
    font: HFONT,
    folder: bool,
    agent: String,
    busy: Vec<String>,
    frame: HWND,
    text: HWND,
    name: HWND,
    hint: HWND,
    chat: HWND,
    /// 两个输入框的底框（窗口里的像素矩形），由外框画
    fields: Vec<RECT>,
    /// 光标最近停在哪个输入框：窗口被激活（系统把焦点给外框）、点过代理按钮（按钮拿走焦点）之后放回这里
    last: Cell<HWND>,
    radius: i32,
}

thread_local! {
    /// 表单只在输入区进程的界面线程上用。控件会把消息同步送回外框（重画、要颜色），窗口过程里会再借一次，
    /// 所以平时只共享地借；只有换代理时独占地借一下，改完马上放开
    static FORM: RefCell<Option<Form>> = const { RefCell::new(None) };
}

/// 借表单来用（共享地借）；还没建好时为空
fn with_form<T>(f: impl FnOnce(&Form) -> T) -> Option<T> {
    FORM.with(|cell| cell.borrow().as_ref().map(f))
}

/// 颜色序号：底色、字色、边框色、强调色、弱化字色、输入框底色
const BG: usize = 0;
const FG: usize = 1;
const BORDER: usize = 2;
const ACCENT: usize = 3;
const MUTED: usize = 4;
const FIELD: usize = 5;

/// 一个以 0 结尾的 UTF-16 字符串
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// 一段文字用字体 `font` 排成一行的宽（像素）
fn text_w(font: HFONT, s: &str) -> i32 {
    let words: Vec<u16> = s.encode_utf16().collect();
    let mut size = SIZE::default();
    unsafe {
        let dc = GetDC(None);
        let old = SelectObject(dc, font.into());
        let _ = GetTextExtentPoint32W(dc, &words, &mut size);
        SelectObject(dc, old);
        ReleaseDC(None, dc);
    }
    size.cx
}

/// 代理按钮 `act`（Claude 或 AGY）对应的代理名（发给 Orca 的那个）
fn agent_of(act: Act) -> &'static str {
    agent_id(if act == Act::Agy { AgentKind::Agy } else { AgentKind::Claude })
}

/// 代理的显示名
fn agent_label(agent: &str) -> &'static str {
    if agent == agent_of(Act::Agy) { "AGY" } else { "Claude" }
}

/// 选中的代理这时能不能轻量聊天；不能时是提示
fn busy_hint(form: &Form) -> Option<String> {
    form.busy.contains(&form.agent).then(|| format!("{} {}", agent_label(&form.agent), tr("正在运行或等你确认，单击对话栏去 Orca 里看", "is busy; click the bar to see it in Orca")))
}

/// 平常的提示：怎么发
fn usage_hint(folder: bool) -> &'static str {
    if folder { tr("回车发送", "Enter to send") } else { tr("回车轻量聊天 · Ctrl+回车开启工作树", "Enter to chat · Ctrl+Enter for a new tree") }
}

/// 换了代理之后：按它能不能聊天启用、停用「轻量聊天」，提示随之换，两个代理按钮重画
fn refresh(form: &Form) {
    unsafe {
        let hint = busy_hint(form);
        let _ = EnableWindow(form.chat, hint.is_none());
        let words = wide(hint.as_deref().unwrap_or(usage_hint(form.folder)));
        let _ = SetWindowTextW(form.hint, PCWSTR(words.as_ptr()));
        for id in [Act::Claude, Act::Agy] {
            if let Ok(button) = GetDlgItem(Some(form.frame), id as i32) {
                let _ = InvalidateRect(Some(button), None, true);
            }
        }
    }
}

/// 画一个按钮（自绘）：代理按钮选中时强调色边框、正文色字，没选中时普通边框、弱化字；「开启工作树」强调色字和边框；
/// 停用的按钮弱化字；按下、选中时铺输入框底色
fn draw_button(form: &Form, d: &DrawItem) {
    let Some(act) = Act::from(d.ctl_id as usize) else { return };
    let pressed = d.item_state & ODS_SELECTED != 0;
    let disabled = d.item_state & ODS_DISABLED != 0;
    let chosen = match act {
        Act::Claude | Act::Agy => form.agent == agent_of(act),
        _ => false,
    };
    let (line, fg) = match act {
        _ if disabled => (BORDER, MUTED),
        Act::Claude | Act::Agy if chosen => (ACCENT, FG),
        Act::Claude | Act::Agy | Act::Cancel => (BORDER, MUTED),
        Act::Tree => (ACCENT, ACCENT),
        Act::Chat | Act::Away => (BORDER, FG),
    };
    let fill = if pressed || chosen { FIELD } else { BG };
    unsafe {
        let dc = d.hdc;
        FillRect(dc, &d.rc_item, form.brushes[BG]);
        let pen = CreatePen(PS_SOLID, 1, form.colors[line]);
        let old_pen = SelectObject(dc, pen.into());
        let old_brush = SelectObject(dc, form.brushes[fill].into());
        let r = d.rc_item;
        let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, form.radius, form.radius);
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        let _ = DeleteObject(pen.into());
        let mut words: Vec<u16> = text_of(d.hwnd_item).encode_utf16().collect();
        let old_font = SelectObject(dc, form.font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, form.colors[fg]);
        let mut rc = r;
        DrawTextW(dc, &mut words, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, old_font);
    }
}

/// 外框窗口：画底色、边框和两个输入框的底框；输入框、提示文字要颜色时给；自绘按钮；按钮按下、失去激活时投递动作。
/// 被关掉（Alt+F4 等）时窗口随之销毁，消息循环收到退出消息，算取消
unsafe extern "system" fn frame_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let handled = with_form(|form| match msg {
            WM_CTLCOLOREDIT => {
                let dc = HDC(wp.0 as _);
                SetTextColor(dc, form.colors[FG]);
                SetBkColor(dc, form.colors[FIELD]);
                Some(LRESULT(form.brushes[FIELD].0 as isize))
            }
            WM_CTLCOLORSTATIC => {
                let dc = HDC(wp.0 as _);
                SetTextColor(dc, form.colors[MUTED]);
                SetBkColor(dc, form.colors[BG]);
                Some(LRESULT(form.brushes[BG].0 as isize))
            }
            WM_DRAWITEM => {
                draw_button(form, &*(lp.0 as *const DrawItem));
                Some(LRESULT(1))
            }
            // 外框拿到焦点（被激活时系统给的）：转给光标最近停的输入框
            WM_SETFOCUS => {
                let _ = SetFocus(Some(form.last.get()));
                Some(LRESULT(0))
            }
            WM_COMMAND if (wp.0 >> 16) as u32 == EN_SETFOCUS => {
                form.last.set(HWND(lp.0 as _));
                None
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                FillRect(dc, &rc, form.brushes[BG]);
                FrameRect(dc, &rc, form.brushes[BORDER]);
                let pen = CreatePen(PS_SOLID, 1, form.colors[BORDER]);
                let old_pen = SelectObject(dc, pen.into());
                let old_brush = SelectObject(dc, form.brushes[FIELD].into());
                for f in &form.fields {
                    let _ = RoundRect(dc, f.left, f.top, f.right, f.bottom, form.radius, form.radius);
                }
                SelectObject(dc, old_brush);
                SelectObject(dc, old_pen);
                let _ = DeleteObject(pen.into());
                let _ = EndPaint(hwnd, &ps);
                Some(LRESULT(0))
            }
            _ => None,
        })
        .flatten();
        if let Some(r) = handled {
            return r;
        }
        match msg {
            WM_COMMAND if (wp.0 >> 16) as u32 == BN_CLICKED && Act::from(wp.0 & 0xFFFF).is_some() => {
                let _ = PostMessageW(Some(hwnd), WM_APP_ACT, WPARAM(wp.0 & 0xFFFF), LPARAM(0));
                LRESULT(0)
            }
            WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                let _ = PostMessageW(Some(hwnd), WM_APP_ACT, WPARAM(Act::Away as usize), LPARAM(0));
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

/// 输入区进程这头：照命令行参数（`ARG` 之后的部分）盖一张表单，等用户发出或离开。有结果时写成一行 JSON 到标准输出、返回 0；
/// Esc、窗口被关掉、参数不对时返回 1
pub fn run(args: &[String]) -> i32 {
    let Some(req) = Request::from_args(args) else { return 1 };
    set_lang(Some(req.en));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let Some(frame) = open(&req) else { return 1 };
        let _ = ShowWindow(frame, SW_SHOW);
        let _ = SetForegroundWindow(frame);
        with_form(|form| SetFocus(Some(form.last.get())));
        let Some(out) = pump(frame) else { return 1 };
        let mut stdout = std::io::stdout();
        if stdout.write_all(out.to_json().as_bytes()).and_then(|()| stdout.flush()).is_err() {
            return 1;
        }
        0
    }
}

/// 建好表单（还不显示）：照 `req` 摆好位置、配好颜色和字体，放进草稿，光标停在话里（Git 项目已有话没名称时停在名称里）。建不了时为空
fn open(req: &Request) -> Option<HWND> {
    let colors = req.colors.map(colorref);
    let px = |dip: f32| (dip * req.scale).round() as i32;
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = w!("DecklineCompose");
        let wc = WNDCLASSW { lpfnWndProc: Some(frame_proc), lpszClassName: class, hInstance: instance, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
        RegisterClassW(&wc);
        let (l, t, w, h) = req.rect;
        // 工具窗口：任务栏上没有按钮；置顶，盖在 Deckline 上面
        let frame = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, class, w!("Deckline"), WS_POPUP, l, t, w, h, None, None, Some(instance), None).ok()?;
        let face = wide(FONT_UI);
        let font = CreateFontW(-px(FONT), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32, PCWSTR(face.as_ptr()));
        let child = |class: PCWSTR, text: &str, style: u32, rc: RECT, id: usize| -> Option<HWND> {
            let words = wide(text);
            let style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style);
            let h = CreateWindowExW(WINDOW_EX_STYLE(0), class, PCWSTR(words.as_ptr()), style, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, Some(frame), Some(HMENU(id as *mut _)), Some(instance), None).ok()?;
            SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            Some(h)
        };
        let (pad, line, gap) = (px(PAD), px(LINE), px(GAP));
        let right = w - pad;
        let mut top = pad;
        // 第一行：两个代理按钮，右边是话的输入框
        let agent_w = px(AGENT_W);
        child(w!("BUTTON"), "Claude", BS_OWNERDRAW, RECT { left: pad, top, right: pad + agent_w, bottom: top + line }, Act::Claude as usize)?;
        let agy_left = pad + agent_w + px(BTN_GAP);
        child(w!("BUTTON"), "AGY", BS_OWNERDRAW, RECT { left: agy_left, top, right: agy_left + agent_w, bottom: top + line }, Act::Agy as usize)?;
        let mut fields = Vec::new();
        let field = |left: i32, top: i32| RECT { left, top, right, bottom: top + line };
        // 输入框比底框小一圈，在底框里垂直居中
        let inner = |f: RECT| {
            let text_h = px(FONT * LINE_SPACING);
            let dy = ((f.bottom - f.top) - text_h).max(0) / 2;
            RECT { left: f.left + px(INSET), top: f.top + dy, right: f.right - px(INSET), bottom: f.top + dy + text_h }
        };
        let text_field = field(agy_left + agent_w + gap, top);
        fields.push(text_field);
        let text = child(w!("EDIT"), &req.text, ES_AUTOHSCROLL, inner(text_field), 0)?;
        SendMessageW(text, EM_LIMITTEXT, Some(WPARAM(MAX_TEXT)), None);
        top += line + gap;
        // 第二行（Git 项目）：「名称」和名称的输入框
        let mut name = HWND::default();
        if !req.folder {
            child(w!("STATIC"), tr("名称", "Name"), SS_CENTERIMAGE, RECT { left: pad, top, right: pad + px(LABEL_W), bottom: top + line }, 0)?;
            let name_field = field(pad + px(LABEL_W), top);
            fields.push(name_field);
            name = child(w!("EDIT"), &req.name, ES_AUTOHSCROLL, inner(name_field), 0)?;
            SendMessageW(name, EM_LIMITTEXT, Some(WPARAM(MAX_NAME)), None);
            top += line + gap;
        }
        // 最后一行：提示，右边是按钮（从右往左排）
        top += px(2.0);
        let mut x = right;
        let mut button = |word: &str, act: Act| -> Option<HWND> {
            let bw = text_w(font, word) + 2 * px(BTN_PAD);
            let h = child(w!("BUTTON"), word, BS_OWNERDRAW, RECT { left: x - bw, top, right: x, bottom: top + line }, act as usize)?;
            x -= bw + px(BTN_GAP);
            Some(h)
        };
        if !req.folder {
            button(tr("+ 开启工作树", "+ New tree"), Act::Tree)?;
        }
        let chat = button(tr("轻量聊天", "Chat"), Act::Chat)?;
        button(tr("取消", "Cancel"), Act::Cancel)?;
        let hint = child(w!("STATIC"), "", SS_CENTERIMAGE | SS_ENDELLIPSIS, RECT { left: pad, top, right: x - px(BTN_GAP), bottom: top + line }, 0)?;

        let brushes = colors.map(|c| CreateSolidBrush(c));
        let agent = agent_of(if req.agent == agent_of(Act::Agy) { Act::Agy } else { Act::Claude });
        let first = if !req.folder && !req.text.is_empty() && req.name.is_empty() { name } else { text };
        let form = Form { colors, brushes, font, folder: req.folder, agent: agent.into(), busy: req.busy.clone(), frame, text, name, hint, chat, fields, last: Cell::new(first), radius: px(RADIUS) };
        FORM.with(|cell| *cell.borrow_mut() = Some(form));
        with_form(refresh);
        SendMessageW(first, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        Some(frame)
    }
}

/// 照此刻表单里的内容和动作 `act` 算出结果：话要写了才能发；轻量聊天还要选中的代理不忙；开启工作树还要有名称。
/// 发不了时返回提示（和要把光标放到哪个输入框），能发时返回结果
fn decide(form: &Form, act: Act) -> std::result::Result<Outcome, (String, HWND)> {
    let (agent, text) = (form.agent.clone(), text_of(form.text).trim().to_string());
    let name = if form.folder { String::new() } else { text_of(form.name).trim().to_string() };
    match act {
        Act::Away => Ok(Outcome::Draft(Draft { agent, name, text: text_of(form.text) })),
        _ if text.is_empty() => Err((tr("先写点什么", "Write something first").into(), form.text)),
        Act::Chat => match busy_hint(form) {
            Some(hint) => Err((hint, form.text)),
            None => Ok(Outcome::Chat { agent, text }),
        },
        Act::Tree if name.is_empty() => Err((tr("开启工作树要先填名称", "A new tree needs a name").into(), form.name)),
        _ => Ok(Outcome::Tree { agent, name, text }),
    }
}

/// 一个按键或投递来的消息是表单里的哪个动作；Tab 当场切换输入框（返回空）。不是这些时为空
fn act_of(msg: &MSG) -> Option<Act> {
    let key = msg.wParam.0 as u16;
    unsafe {
        match msg.message {
            WM_KEYDOWN if key == VK_RETURN.0 => with_form(|form| if !form.folder && (GetKeyState(VK_CONTROL.0 as i32) < 0 || GetFocus() == form.name) { Act::Tree } else { Act::Chat }),
            WM_APP_ACT => Act::from(msg.wParam.0),
            _ => None,
        }
    }
}

/// Tab、Shift+Tab：光标在话和名称两个输入框之间换，换过去全选（文件夹项目只有一个输入框，什么都不做）
fn tab(back: bool) {
    with_form(|form| {
        if form.folder {
            return;
        }
        unsafe {
            let to = if (GetFocus() == form.text) != back { form.name } else { form.text };
            let _ = SetFocus(Some(to));
            SendMessageW(to, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    });
}

/// 跑表单的消息循环，等用户发出、取消或离开。回车、Esc、Tab 在交给输入框之前截下（单行输入框收到它们会响一声）；
/// 按钮和失去激活由外框投递动作。发不了时换上提示、光标移过去，接着等
fn pump(frame: HWND) -> Option<Outcome> {
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let key = msg.wParam.0 as u16;
            match msg.message {
                WM_KEYDOWN if key == VK_ESCAPE.0 => return None,
                WM_KEYDOWN if key == VK_TAB.0 => {
                    tab(GetKeyState(VK_SHIFT.0 as i32) < 0);
                    continue;
                }
                WM_CHAR if key == 0x0D || key == 0x1B || key == 0x09 => continue,
                _ => {}
            }
            let Some(act) = act_of(&msg) else {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                continue;
            };
            match act {
                Act::Cancel => return None,
                Act::Claude | Act::Agy => {
                    let agent = agent_of(act);
                    FORM.with(|cell| {
                        if let Some(form) = cell.borrow_mut().as_mut() {
                            form.agent = agent.into();
                        }
                    });
                    // 按钮按下时拿走了焦点：放回输入框，接着打字、回车照旧
                    with_form(|form| {
                        refresh(form);
                        let _ = SetFocus(Some(form.last.get()));
                    });
                }
                // 窗口被关掉时失去激活也会投递这一条：窗口已经不在，算取消
                Act::Away if !IsWindow(Some(frame)).as_bool() => return None,
                _ => match with_form(|form| decide(form, act))? {
                    Ok(out) => return Some(out),
                    Err((hint, focus)) => with_form(|form| {
                        let words = wide(&hint);
                        let _ = SetWindowTextW(form.hint, PCWSTR(words.as_ptr()));
                        let _ = SetFocus(Some(focus));
                    })
                    .unwrap_or_default(),
                },
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Request {
        Request {
            rect: (-1200, 340, 520, 118),
            scale: 1.25,
            colors: [0x1B202A, 0xE8EDF4, 0x2A3140, 0x52BEDE, 0x808C9E, 0x262E3D],
            en: false,
            folder: false,
            agent: "antigravity".into(),
            busy: vec!["claude".into()],
            name: "登录 | 重做".into(),
            text: "看看 \"构建\" 为什么慢".into(),
        }
    }

    #[test]
    fn a_request_goes_through_the_command_line_and_comes_back_the_same() {
        let req = sample();
        assert_eq!(Request::from_args(&req.to_args()), Some(req.clone()));
        let free = Request { busy: vec![], folder: true, en: true, name: String::new(), text: String::new(), ..req.clone() };
        assert_eq!(Request::from_args(&free.to_args()), Some(free));
        // 缺参数、认不出的值：不开输入区
        let args = req.to_args();
        assert_eq!(Request::from_args(&args[..16]), None);
        for (i, bad) in [(4, "0"), (5, "zz"), (11, "fr"), (12, "svn")] {
            let mut args = args.clone();
            args[i] = bad.into();
            assert_eq!(Request::from_args(&args), None, "{bad}");
        }
    }

    #[test]
    fn outcomes_go_through_one_line_of_json_and_come_back_the_same() {
        for out in [
            Outcome::Chat { agent: "claude".into(), text: "第一行 \"引号\"\\ 结束".into() },
            Outcome::Tree { agent: "antigravity".into(), name: "login-fix".into(), text: "修登录".into() },
            Outcome::Draft(Draft { agent: "claude".into(), name: String::new(), text: "  没写完".into() }),
        ] {
            let line = out.to_json();
            assert!(!line.contains('\n'));
            assert_eq!(Outcome::from_json(&line), Some(out));
        }
        assert_eq!(Outcome::from_json("{\"act\":\"send\",\"agent\":\"claude\",\"name\":\"\",\"text\":\"x\"}"), None);
        assert_eq!(Outcome::from_json("not json"), None);
    }

    /// 一个摆在所有显示器之外的表单（不显示、不抢焦点）
    fn offscreen(req: Request) -> HWND {
        open(&Request { rect: (-30_000, -30_000, 520, 118), ..req }).expect("建不了输入区")
    }

    #[test]
    fn the_form_refuses_what_it_cannot_send_and_says_why() {
        let frame = offscreen(Request { text: String::new(), name: String::new(), agent: "claude".into(), ..sample() });
        with_form(|form| {
            // 什么都没写
            assert!(decide(form, Act::Chat).is_err());
            unsafe {
                let _ = SetWindowTextW(form.text, w!("看看构建"));
            }
            // Claude 正忙：不能轻量聊天；开启工作树还缺名称
            assert!(decide(form, Act::Chat).is_err());
            let Err((_, focus)) = decide(form, Act::Tree) else { panic!("没名称也开了工作树") };
            assert_eq!(focus, form.name);
            unsafe {
                let _ = SetWindowTextW(form.name, w!(" build-speed "));
            }
            assert_eq!(decide(form, Act::Tree), Ok(Outcome::Tree { agent: "claude".into(), name: "build-speed".into(), text: "看看构建".into() }));
            // 点到别处：原样交回草稿
            assert_eq!(decide(form, Act::Away), Ok(Outcome::Draft(Draft { agent: "claude".into(), name: "build-speed".into(), text: "看看构建".into() })));
        });
        // 换成不忙的 AGY 就能聊天
        FORM.with(|cell| cell.borrow_mut().as_mut().unwrap().agent = "antigravity".into());
        assert_eq!(with_form(|form| decide(form, Act::Chat)), Some(Ok(Outcome::Chat { agent: "antigravity".into(), text: "看看构建".into() })));
        unsafe {
            let _ = DestroyWindow(frame);
        }
    }

    #[test]
    fn focus_goes_back_to_the_last_input_after_the_frame_or_a_button_takes_it() {
        let frame = offscreen(sample());
        unsafe {
            let _ = ShowWindow(frame, SW_SHOWNOACTIVATE);
            let (text, name, chat) = with_form(|f| (f.text, f.name, f.chat)).unwrap();
            // 一打开光标在话里；进过名称框就记下名称框
            assert_eq!(with_form(|f| f.last.get()), Some(text));
            let _ = SetFocus(Some(name));
            assert_eq!(with_form(|f| f.last.get()), Some(name));
            // 按钮拿走焦点（点了代理按钮）：记下的还是名称框
            let _ = SetFocus(Some(chat));
            assert_eq!(with_form(|f| f.last.get()), Some(name));
            // 外框拿到焦点（窗口被激活时系统给的）：转回名称框
            let _ = SetFocus(Some(frame));
            assert_eq!(GetFocus(), name);
            let _ = DestroyWindow(frame);
        }
    }

    #[test]
    fn closing_the_form_window_counts_as_cancel() {
        let frame = offscreen(sample());
        unsafe {
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
        }
        assert_eq!(pump(frame), None);
    }
}
