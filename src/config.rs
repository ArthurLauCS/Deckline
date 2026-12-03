//! 界面文字的语言；本地设置（手动选的主题和语言、高亮模式、记住的窗口位置、简短名、通用对话栏的专用终端、隐藏和回收站、
//! 托管策略、项目编排）的结构、读写与换算；命令行参数的取值和设置放在哪个目录。全部界面文字都经 `tr` 取，中英文各写一份。
//! 设置存在数据目录下的 config.txt 里，每行一个键和值，中间一个竖线：`theme|dark` 或 `theme|light`；`lang|zh` 或 `lang|en`；
//! `motion|calm`（静默省电）；`place|设备名|左|上|右|下`，是窗口四条边在那块显示器工作区里的比例；
//! `dock|设备名|左|宽|高`（吸顶着：窗口左边、宽、展开时的高在那块显示器工作区里的比例；吸顶时 `place` 不动，留着普通时的位置）；
//! `lock|off`（不贴合 Orca，没有这行是锁定贴合）；
//! `name|工作树编号|简短名`；`chat|项目编号|代理|面板标识`；`hide|工作树编号`（隐藏）；`keep|工作树编号`（自动隐藏后用户又显示出来的，
//! 自动隐藏不再动它）；`bin|放进回收站的时刻（毫秒）|工作树编号|显示的名字`；`sleep|小时数`（闲置自动休眠，没有这行是关）；
//! `hidemerged|on`（已合并分支自动隐藏）；`safedelete|off`（关掉删除安全保护，没有这行是开）；`autoname|on`（自动取名，没有这行是关）；
//! `auto|{JSON}`（一个工作树的自动取名记录，字段见 `AutoName`）；`editor|cursor`（默认打开编辑器，没有这行是 VS Code）；
//! `tz|beijing` 或 `tz|utc`（显示时刻的时区，没有这行是本机）；`alert|90` 或 `alert|off`（额度提醒线，没有这行是 80%）；
//! `ping|on`（本机空闲自动打卡）；`cacheread|on`（Token 合计算缓存读取）；`weekly|on`（热力图按周）；
//! `claudetile|migrated`（已从 ClaudeTile 迁入过，见 `migrate`）；之后是项目编排的几种行（写法见 `deck`）。
//! 键名和值的写法发布后不再改。这里不碰窗口；设置文件之外的文件不读不写。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Globalization::GetUserDefaultUILanguage;

use crate::clock::Tz;
use crate::deck::Deck;
use crate::editors::Editor;
use crate::json::{Json, quote};
use crate::meter::Alert;

/// 界面用英文（真）还是中文（假）
#[cfg(not(test))]
static EN: AtomicBool = AtomicBool::new(false);

#[cfg(not(test))]
fn with_en<T>(f: impl FnOnce(&AtomicBool) -> T) -> T {
    f(&EN)
}

// 测试里每个线程各一份：并行的用例切换语言时互不影响
#[cfg(test)]
thread_local! { static EN: AtomicBool = const { AtomicBool::new(false) } }

#[cfg(test)]
fn with_en<T>(f: impl FnOnce(&AtomicBool) -> T) -> T {
    EN.with(f)
}

/// 设置文件的名字，放在数据目录下
const FILE: &str = "config.txt";

/// 显示器的工作区（能放窗口的区域）：左、上、右、下，像素
pub type WorkArea = (i32, i32, i32, i32);

/// 设定界面语言：`Some` 强制中文或英文，`None` 跟随系统界面语言
pub fn set_lang(en: Option<bool>) {
    // 主语言号在低 10 位，0x04 是中文
    let en = en.unwrap_or_else(|| (unsafe { GetUserDefaultUILanguage() } & 0x3FF) != 0x04);
    with_en(|e| e.store(en, Relaxed));
}

/// 界面文字按当前语言取中文或英文
pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if is_en() { en } else { zh }
}

/// 界面现在是不是英文
pub fn is_en() -> bool {
    with_en(|e| e.load(Relaxed))
}

/// 一句话里的冒号：中文用全角，英文用半角加空格
pub fn colon() -> &'static str {
    tr("：", ": ")
}

/// 括起补充说明：中文用全角括号，英文前面空一格
pub fn paren(s: &str) -> String {
    if is_en() { format!(" ({s})") } else { format!("（{s}）") }
}

/// 引起一个名字：中文用书名号，英文用双引号
pub fn quoted(s: &str) -> String {
    if is_en() { format!("\"{s}\"") } else { format!("「{s}」") }
}

/// 本地设置。没有手动切换过主题、没有拖动过窗口时，对应的项为空，文件里也没有那一行
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    /// 手动选的主题：真为暗色；为空时跟随系统
    pub theme: Option<bool>,
    /// 手动选的语言：真为英文；为空时跟随系统界面语言
    pub lang: Option<bool>,
    /// 静默省电：待确认、运行中的高亮全部静止，不放呼吸和旋转
    pub calm: bool,
    /// 记住的窗口位置（不吸顶时的）
    pub place: Option<Place>,
    /// 吸顶着：贴在哪块显示器的顶边、在哪；没吸顶时为空
    pub dock: Option<DockPlace>,
    /// 解除了贴合 Orca（默认锁定：贴在 Orca 主窗口左边、两窗联动，这时不吸顶）
    pub unlocked: bool,
    /// 手动改的简短名，按工作树编号记：有它的工作树锁定，自动取名跳过
    pub names: BTreeMap<String, String>,
    /// 自动取名开着（默认关：每次取名都要用 Claude Code 调一次模型）
    pub auto_name: bool,
    /// 自动取名的记录，按工作树编号记
    pub autos: BTreeMap<String, AutoName>,
    /// 通用对话栏的专用终端：每个项目每个代理一个
    pub chats: Vec<Chat>,
    /// 隐藏的工作树（按编号）：列表里不显示，底栏「显示隐藏」打开时才显示
    pub hidden: BTreeSet<String>,
    /// 自动隐藏之后用户又显示出来的工作树：自动隐藏不再动它
    pub kept: BTreeSet<String>,
    /// 回收站：删掉的工作树先隐藏在这里，到期才真删（按放进来的先后）
    pub bin: Vec<Binned>,
    /// 托管策略
    pub policy: Policy,
    /// 项目编排（顶层顺序、分组、折叠）；没有编排过时为空，项目照 Orca 的顺序平铺
    pub deck: Deck,
    /// 默认打开编辑器：没开编辑器的工作树行里点一下用它打开
    pub editor: Editor,
    /// 额度、唤醒时刻用哪个时区显示；额度用到多少变琥珀色
    pub tz: Tz,
    pub alert: Alert,
    /// 本机空闲自动打卡（配对了 VPS 时由 VPS 接管，不打）
    pub ping: bool,
    /// Token 合计算不算缓存读取；热力图按周显示
    pub cache_read: bool,
    pub weekly: bool,
    /// 已从 ClaudeTile 迁入过
    pub migrated: bool,
}

/// 回收站里的一个工作树：编号、放进来时显示的名字（工作树没了也认得出），和放进来的时刻（毫秒）
#[derive(Clone, Debug, PartialEq)]
pub struct Binned {
    pub id: String,
    pub label: String,
    pub at: i64,
}

/// 托管策略：闲置多少小时自动休眠（为空是不自动休眠）、已合并分支自动隐藏、删除安全保护（删除先进回收站，到期才真删）
#[derive(Clone, Debug, PartialEq)]
pub struct Policy {
    pub sleep_hours: Option<u32>,
    pub hide_merged: bool,
    pub safe_delete: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Policy { sleep_hours: None, hide_merged: false, safe_delete: true }
    }
}

/// 一个工作树最近一次自动取名的记录：取到的名字（模型说没有可取的为空）、什么时候取的（毫秒）、当时的分支、当时工作树里的
/// 代理会话（Orca 的会话编号），记下的首轮提问，和 Deckline 写到 Orca 卡片标题上的名字（没写过、或卡片被用户手动改过名后为空）
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AutoName {
    pub name: String,
    pub at: i64,
    pub branch: String,
    pub sessions: Vec<String>,
    pub first: String,
    pub orca: Option<String>,
}

impl AutoName {
    /// 写成设置文件里 `auto|` 后面的 JSON
    fn to_json(&self, id: &str) -> String {
        let sessions: Vec<String> = self.sessions.iter().map(|s| quote(s)).collect();
        let orca = self.orca.as_deref().map_or_else(|| "null".to_string(), quote);
        format!(
            "{{\"id\":{},\"name\":{},\"at\":{},\"branch\":{},\"sessions\":[{}],\"first\":{},\"orca\":{orca}}}",
            quote(id),
            quote(&self.name),
            self.at,
            quote(&self.branch),
            sessions.join(","),
            quote(&self.first)
        )
    }

    /// 读回 `to_json` 写的：没有工作树编号时认不出
    fn from_json(text: &str) -> Option<(String, AutoName)> {
        let j = Json::parse(text)?;
        let id = j.get("id").str().filter(|id| !id.is_empty())?.to_string();
        let text = |k: &str| j.get(k).str().unwrap_or_default().to_string();
        let auto = AutoName {
            name: text("name"),
            at: j.get("at").num().unwrap_or(0.0) as i64,
            branch: text("branch"),
            sessions: j.get("sessions").arr().iter().filter_map(Json::str).map(String::from).collect(),
            first: text("first"),
            orca: j.get("orca").str().map(String::from),
        };
        Some((id, auto))
    }
}

/// 闲置自动休眠可选的小时数，打开时默认第二个
pub const SLEEP_CHOICES: [u32; 4] = [1, 2, 4, 8];

/// 通用对话栏的一个专用终端：Deckline 在项目主工作区里替这个代理开的那一个，按 Orca 的面板标识认
#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    /// Orca 的项目编号
    pub project: String,
    /// Orca 的代理名：`claude` 或 `antigravity`
    pub agent: String,
    /// 专用终端的面板标识（Deckline 新开它时定的，见 `sync::fresh_pane`）
    pub pane: String,
}

impl Config {
    /// 项目 `project` 里代理 `agent` 的专用终端的面板标识
    pub fn chat_pane(&self, project: &str, agent: &str) -> Option<&str> {
        self.chats.iter().find(|c| c.project == project && c.agent == agent).map(|c| c.pane.as_str())
    }

    /// 记下项目 `project` 里代理 `agent` 的专用终端（换掉原来记的那个）
    pub fn set_chat(&mut self, project: &str, agent: &str, pane: &str) {
        self.chats.retain(|c| !(c.project == project && c.agent == agent));
        self.chats.push(Chat { project: project.into(), agent: agent.into(), pane: pane.into() });
    }

    /// 改工作树 `id` 的简短名：去掉首尾空白和换行，空的就是清掉（回到自动的标题）。变了返回真
    pub fn set_name(&mut self, id: &str, name: &str) -> bool {
        let clean: String = name.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string();
        let before = self.names.get(id).cloned();
        if clean.is_empty() {
            self.names.remove(id);
        } else {
            self.names.insert(id.to_string(), clean);
        }
        self.names.get(id) != before.as_ref()
    }

    /// 工作树 `id` 显示的简短名，和它是不是自动取的：手动改的优先，其次是自动取到的（模型说没有可取的不算）；都没有时为空
    pub fn shown_name(&self, id: &str) -> Option<(&str, bool)> {
        if let Some(name) = self.names.get(id) {
            return Some((name, false));
        }
        self.autos.get(id).filter(|a| !a.name.is_empty()).map(|a| (a.name.as_str(), true))
    }
}

/// 记住的窗口位置：所在显示器的设备名（如 `\\.\DISPLAY1`），和窗口左、上、右、下四条边在它工作区里的比例
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub mon: String,
    pub frac: [f32; 4],
}

/// 记住的吸顶：贴在哪块显示器（设备名）的顶边，和窗口左边、宽、展开时的高在它工作区里的比例
#[derive(Clone, Debug, PartialEq)]
pub struct DockPlace {
    pub mon: String,
    pub frac: [f32; 3],
}

impl Config {
    /// 把配置文件的文字读成设置：认不出的行和值跳过，缺的项取默认（主题跟随系统、没有记住的位置）
    pub fn parse(text: &str) -> Config {
        let mut c = Config::default();
        // 编排的组内项目行归最近一个分组行
        let mut group = None;
        // 用记事本存成带 BOM 的 UTF-8 时第一行前面多一个 BOM，不去掉就读不出第一项
        for line in text.trim_start_matches('\u{feff}').lines() {
            let Some((key, value)) = line.split_once('|') else { continue };
            if c.deck.read(key, value, &mut group) {
                continue;
            }
            match (key, value) {
                ("theme", "dark") => c.theme = Some(true),
                ("theme", "light") => c.theme = Some(false),
                ("lang", "en") => c.lang = Some(true),
                ("lang", "zh") => c.lang = Some(false),
                ("motion", "calm") => c.calm = true,
                ("lock", "off") => c.unlocked = true,
                ("name", _) => {
                    if let Some((id, name)) = value.split_once('|')
                        && !id.is_empty()
                    {
                        c.set_name(id, name);
                    }
                }
                ("chat", _) => {
                    let mut parts = value.splitn(3, '|');
                    if let (Some(project), Some(agent), Some(pane)) = (parts.next(), parts.next(), parts.next())
                        && !project.is_empty()
                        && !pane.is_empty()
                        && c.chat_pane(project, agent).is_none()
                    {
                        c.set_chat(project, agent, pane);
                    }
                }
                ("hide", id) if !id.is_empty() => {
                    c.hidden.insert(id.to_string());
                }
                ("keep", id) if !id.is_empty() => {
                    c.kept.insert(id.to_string());
                }
                ("bin", _) => {
                    let mut parts = value.splitn(3, '|');
                    if let (Some(Ok(at)), Some(id), Some(label)) = (parts.next().map(str::parse), parts.next(), parts.next())
                        && !id.is_empty()
                        && !c.bin.iter().any(|b| b.id == id)
                    {
                        c.bin.push(Binned { id: id.into(), label: label.into(), at });
                    }
                }
                ("sleep", hours) => c.policy.sleep_hours = hours.parse().ok().filter(|h| SLEEP_CHOICES.contains(h)),
                ("hidemerged", "on") => c.policy.hide_merged = true,
                ("safedelete", "off") => c.policy.safe_delete = false,
                ("autoname", "on") => c.auto_name = true,
                ("editor", "cursor") => c.editor = Editor::Cursor,
                ("tz", _) => c.tz = Tz::from_key(value).unwrap_or_default(),
                ("alert", _) => c.alert = Alert::from_key(value).unwrap_or_default(),
                ("ping", "on") => c.ping = true,
                ("cacheread", "on") => c.cache_read = true,
                ("weekly", "on") => c.weekly = true,
                ("claudetile", "migrated") => c.migrated = true,
                ("auto", _) => {
                    if let Some((id, auto)) = AutoName::from_json(value) {
                        c.autos.entry(id).or_insert(auto);
                    }
                }
                ("place", _) => {
                    if let Some((mon, frac)) = fractions(value) {
                        c.place = Some(Place { mon, frac });
                    }
                }
                ("dock", _) => {
                    if let Some((mon, frac)) = fractions(value) {
                        c.dock = Some(DockPlace { mon, frac });
                    }
                }
                _ => {}
            }
        }
        c.deck.finish_reading();
        c
    }

    /// 把设置写成配置文件的文字：只写手动选过的主题和语言、选了的静默省电、记住过的位置、解除了的贴合、改过的简短名、开过的专用终端、
    /// 隐藏的、回收站里的、和默认不同的托管策略、开了的自动取名和自动取名的记录、和默认不同的编辑器、时区和提醒线、开了的三个开关、
    /// 迁入过的记号，以及编排过的项目；用 `parse` 读回来与原来相等
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if let Some(dark) = self.theme {
            s += if dark { "theme|dark\n" } else { "theme|light\n" };
        }
        if let Some(en) = self.lang {
            s += if en { "lang|en\n" } else { "lang|zh\n" };
        }
        if self.calm {
            s += "motion|calm\n";
        }
        if let Some(Place { mon, frac: [l, t, r, b] }) = &self.place {
            s += &format!("place|{mon}|{l}|{t}|{r}|{b}\n");
        }
        if let Some(DockPlace { mon, frac: [l, w, h] }) = &self.dock {
            s += &format!("dock|{mon}|{l}|{w}|{h}\n");
        }
        if self.unlocked {
            s += "lock|off\n";
        }
        for (id, name) in &self.names {
            s += &format!("name|{id}|{name}\n");
        }
        for c in &self.chats {
            s += &format!("chat|{}|{}|{}\n", c.project, c.agent, c.pane);
        }
        for id in &self.hidden {
            s += &format!("hide|{id}\n");
        }
        for id in &self.kept {
            s += &format!("keep|{id}\n");
        }
        for b in &self.bin {
            s += &format!("bin|{}|{}|{}\n", b.at, b.id, b.label.replace(['\r', '\n'], " "));
        }
        if let Some(hours) = self.policy.sleep_hours {
            s += &format!("sleep|{hours}\n");
        }
        if self.policy.hide_merged {
            s += "hidemerged|on\n";
        }
        if !self.policy.safe_delete {
            s += "safedelete|off\n";
        }
        if self.auto_name {
            s += "autoname|on\n";
        }
        for (id, a) in &self.autos {
            s += &format!("auto|{}\n", a.to_json(id));
        }
        if self.editor != Editor::default() {
            s += &format!("editor|{}\n", self.editor.key());
        }
        if self.tz != Tz::default() {
            s += &format!("tz|{}\n", self.tz.key());
        }
        if self.alert != Alert::default() {
            s += &format!("alert|{}\n", self.alert.key());
        }
        for (on, line) in [(self.ping, "ping|on\n"), (self.cache_read, "cacheread|on\n"), (self.weekly, "weekly|on\n"), (self.migrated, "claudetile|migrated\n")] {
            if on {
                s += line;
            }
        }
        s + &self.deck.to_text()
    }
}

/// 读 `设备名|比例|比例…` 这样的值：设备名之后要正好 `N` 个有限的数
fn fractions<const N: usize>(value: &str) -> Option<(String, [f32; N])> {
    let mut parts = value.split('|');
    let mon = parts.next().unwrap_or_default().to_string();
    let frac: Option<Vec<f32>> = parts.map(|v| v.parse().ok().filter(|f: &f32| f.is_finite())).collect();
    Some((mon, frac?.try_into().ok()?))
}

/// 窗口矩形 `r`（左、上、宽、高，像素）换算成四条边在显示器工作区 `work` 里的比例：左、上、右、下
pub fn to_frac(r: (i32, i32, i32, i32), work: WorkArea) -> [f32; 4] {
    let x = |v: i32| (v - work.0) as f32 / (work.2 - work.0) as f32;
    let y = |v: i32| (v - work.1) as f32 / (work.3 - work.1) as f32;
    [x(r.0), y(r.1), x(r.0 + r.2), y(r.1 + r.3)]
}

/// 四条边的比例换算回显示器工作区 `work` 上的窗口矩形（左、上、宽、高，像素），四舍五入到整像素
pub fn to_px(frac: [f32; 4], work: WorkArea) -> (i32, i32, i32, i32) {
    let x = |f: f32| work.0 + (f * (work.2 - work.0) as f32).round() as i32;
    let y = |f: f32| work.1 + (f * (work.3 - work.1) as f32).round() as i32;
    let (left, top) = (x(frac[0]), y(frac[1]));
    (left, top, x(frac[2]) - left, y(frac[3]) - top)
}

/// 读回上次保存的设置：数据目录 `dir` 下的设置文件不在或读不了时是默认设置
pub fn load(dir: &Path) -> Config {
    Config::parse(&decode(&std::fs::read(dir.join(FILE)).unwrap_or_default()))
}

/// 设置文件的内容换成文字。本程序写的是 UTF-8；手改过的文件也认：带 BOM 的 UTF-8、UTF-16（记事本、PowerShell 存的），
/// 和别的编码（认不出的字换成替换符，每一行的格式还在，编排不会整份丢掉）
fn decode(bytes: &[u8]) -> String {
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()),
        [0xFE, 0xFF, rest @ ..] => String::from_utf16_lossy(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect::<Vec<_>>()),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// 把设置写进数据目录 `dir` 下的设置文件：目录不在就建，写不了时不报错；写到一半断电、崩溃时原来的还是完整的（见 `sys::save_file`）
pub fn save(dir: &Path, cfg: &Config) {
    let _ = std::fs::create_dir_all(dir);
    let _ = crate::sys::save_file(&dir.join(FILE), &cfg.to_text());
}

/// 命令行 `args` 里紧跟在 `key` 后面的那一项
pub fn arg<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.iter().position(|a| a == key).and_then(|i| args.get(i + 1)).map(String::as_str)
}

/// 设置放在哪个目录：命令行有 `--data <目录>` 用它，否则是 %APPDATA%\Deckline
pub fn data_dir(args: &[String]) -> PathBuf {
    arg(args, "--data").map_or_else(|| PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Deckline"), PathBuf::from)
}

/// 测试用的数据目录：系统临时目录下一个还不存在的新路径
#[cfg(test)]
pub fn temp_path() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    std::env::temp_dir().join(format!("deckline-test-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)))
}

/// 测试用：丢掉时把这个目录连同里面的文件删掉
#[cfg(test)]
pub struct TempDir(pub PathBuf);

#[cfg(test)]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_switch() {
        set_lang(Some(true));
        assert_eq!(tr("中文", "English"), "English");
        set_lang(Some(false));
        assert_eq!(tr("中文", "English"), "中文");
        // 不指定时跟随系统界面语言，结果只能是二者之一
        set_lang(None);
        assert!(["中文", "English"].contains(&tr("中文", "English")));
    }

    /// 记在某块显示器上的位置
    fn place(mon: &str, frac: [f32; 4]) -> Option<Place> {
        Some(Place { mon: mon.into(), frac })
    }

    #[test]
    fn settings_written_out_read_back_the_same() {
        let mut arranged = Deck::default();
        arranged.adopt(&["p-a", "p-b", "p-c"]);
        arranged.move_project("p-c", &crate::deck::Target::Merge("p-a".into()));
        arranged.toggle(&crate::deck::Key::Project("p-b".into()));
        let samples = [
            Config::default(),
            Config { theme: Some(true), ..Default::default() },
            Config { theme: Some(false), place: place(r"\\.\DISPLAY2", [-0.25, 0.0, 0.302_083_3, 1.0]), ..Default::default() },
            Config { theme: None, place: place(r"\\.\DISPLAY1", [0.697_916_7, 0.04, 1.0, 0.961_538_5]), ..Default::default() },
            Config { theme: Some(true), place: place(r"\\.\DISPLAY1", [0.5, 0.0, 1.0, 1.0]), deck: arranged.clone(), ..Default::default() },
            Config { lang: Some(true), calm: true, unlocked: true, ..Default::default() },
            Config { lang: Some(false), ..Default::default() },
            Config { editor: Editor::Cursor, ..Default::default() },
            Config { tz: Tz::Beijing, alert: Alert::Off, ping: true, cache_read: true, weekly: true, migrated: true, ..Default::default() },
            Config { tz: Tz::Utc, alert: Alert::At90, ..Default::default() },
        ];
        for c in samples {
            assert_eq!(Config::parse(&c.to_text()), c);
        }
        // 简短名（可以带竖线）和专用终端也照样读回来
        let mut c = Config { deck: arranged, ..Default::default() };
        c.set_name("wt-1", "登录页 | 重做");
        c.set_name("wt-2", "缓存");
        c.set_chat("p-a", "claude", "tab-1:leaf-1");
        c.set_chat("p-a", "antigravity", "tab-2:leaf-2");
        assert_eq!(Config::parse(&c.to_text()), c);
        // 隐藏的、回收站里的（名字可以带竖线）和托管策略也照样读回来
        c.hidden.insert(r"p-a::C:\src\feat".into());
        c.kept.insert(r"p-a::C:\src\old".into());
        c.bin.push(Binned { id: r"p-a::C:\src\gone".into(), label: "旧的 | 实验".into(), at: 1_700_000_000_000 });
        c.policy = Policy { sleep_hours: Some(4), hide_merged: true, safe_delete: false };
        assert_eq!(Config::parse(&c.to_text()), c);
        // 自动取名的开关和记录（名字、分支、提问里可以有竖线、引号、换行；没写过 Orca 卡片的为空）也照样读回来
        c.auto_name = true;
        let auto = AutoName { name: "缓存 | 层".into(), at: 1_796_000_000_123, branch: "feat/a|b".into(), sessions: vec!["s1".into(), "s2".into()], first: "加 \"缓存\"\n再测".into(), orca: Some("缓存层".into()) };
        c.autos.insert(r"p-a::C:\src\feat".into(), auto);
        c.autos.insert("wt-3".into(), AutoName::default());
        assert_eq!(Config::parse(&c.to_text()), c);
        // 吸顶和普通时的位置各记各的
        c.place = place(r"\\.\DISPLAY1", [0.5, 0.0, 1.0, 1.0]);
        c.dock = Some(DockPlace { mon: r"\\.\DISPLAY5".into(), frac: [0.25, 0.302_083_3, 1.0] });
        assert_eq!(Config::parse(&c.to_text()), c);
        // 数不对、不是数的吸顶行不认
        assert_eq!(Config::parse(r"dock|\\.\DISPLAY1|0.1|0.2").dock, None);
        assert_eq!(Config::parse(r"dock|\\.\DISPLAY1|0.1|x|0.3").dock, None);
    }

    #[test]
    fn a_manual_name_wins_over_the_automatic_one_and_an_empty_automatic_name_shows_nothing() {
        let mut c = Config::default();
        assert_eq!(c.shown_name("wt-1"), None);
        c.autos.insert("wt-1".into(), AutoName { name: "自动的".into(), ..Default::default() });
        c.autos.insert("wt-2".into(), AutoName::default());
        assert_eq!(c.shown_name("wt-1"), Some(("自动的", true)));
        assert_eq!(c.shown_name("wt-2"), None, "模型说没有可取的");
        c.set_name("wt-1", "手动的");
        assert_eq!(c.shown_name("wt-1"), Some(("手动的", false)));
        // 认不出的自动取名行（不是 JSON、没有编号）跳过；同一个编号两行只认第一行
        let read = Config::parse("auto|nope\nauto|{\"name\":\"x\"}\nauto|{\"id\":\"a\",\"name\":\"一\"}\nauto|{\"id\":\"a\",\"name\":\"二\"}\nautoname|yes\n");
        assert_eq!(read.autos.len(), 1);
        assert_eq!(read.autos["a"].name, "一");
        assert!(!read.auto_name);
    }

    #[test]
    fn policy_lines_are_only_written_when_they_differ_from_the_defaults_and_odd_values_are_skipped() {
        assert_eq!(Config { policy: Policy::default(), ..Default::default() }.to_text(), "");
        assert_eq!(Config::parse("sleep|3\nsleep|x\n").policy.sleep_hours, None);
        assert_eq!(Config::parse("sleep|8\n").policy.sleep_hours, Some(8));
        // 手改的回收站行：时刻不是数、编号是空的、同一个编号两行，都只认对的第一行
        let read = Config::parse("bin|x|a|名字\nbin|5||名字\nbin|5|a|第一\nbin|6|a|第二\nhide|\n");
        assert_eq!(read.bin, vec![Binned { id: "a".into(), label: "第一".into(), at: 5 }]);
        assert!(read.hidden.is_empty());
    }

    #[test]
    fn names_are_trimmed_and_an_empty_name_goes_back_to_the_automatic_title() {
        let mut c = Config::default();
        assert!(c.set_name("wt-1", "  登录\n页  "));
        assert_eq!(c.names.get("wt-1").map(String::as_str), Some("登录页"));
        assert!(!c.set_name("wt-1", "登录页"), "没变");
        assert!(c.set_name("wt-1", "   "));
        assert!(c.names.is_empty());
        assert!(!c.set_name("wt-1", ""), "本来就没有");
    }

    #[test]
    fn each_project_keeps_one_chat_terminal_per_agent() {
        let mut c = Config::default();
        c.set_chat("p-a", "claude", "t1:l1");
        c.set_chat("p-a", "claude", "t2:l2");
        c.set_chat("p-b", "claude", "t3:l3");
        assert_eq!(c.chat_pane("p-a", "claude"), Some("t2:l2"));
        assert_eq!(c.chat_pane("p-a", "antigravity"), None);
        assert_eq!(c.chats.len(), 2);
        // 手改的文件里同一个项目和代理写了两行：只认第一行
        let read = Config::parse("chat|p-a|claude|t1:l1\nchat|p-a|claude|t2:l2\nchat||claude|t\nchat|p-c|claude|\n");
        assert_eq!(read.chats, vec![Chat { project: "p-a".into(), agent: "claude".into(), pane: "t1:l1".into() }]);
    }

    #[test]
    fn file_has_one_key_and_value_per_line_split_by_a_bar_and_only_what_was_chosen() {
        // 没有手动选过主题、没有拖动过窗口：一行都没有
        assert_eq!(Config::default().to_text(), "");
        assert_eq!(Config { theme: Some(true), ..Default::default() }.to_text(), "theme|dark\n");
        assert_eq!(Config { theme: Some(false), ..Default::default() }.to_text(), "theme|light\n");
        // 位置：设备名和左、上、右、下四个比例，竖线隔开
        let at = place(r"\\.\DISPLAY1", [0.5, 0.0, 1.0, 0.75]);
        assert_eq!(Config { place: at.clone(), ..Default::default() }.to_text(), "place|\\\\.\\DISPLAY1|0.5|0|1|0.75\n");
        assert_eq!(Config { theme: Some(true), place: at.clone(), ..Default::default() }.to_text(), "theme|dark\nplace|\\\\.\\DISPLAY1|0.5|0|1|0.75\n");
        // 编排过的项目接在后面
        let mut deck = Deck::default();
        deck.adopt(&["p-a"]);
        assert_eq!(Config { theme: Some(true), place: at, deck, ..Default::default() }.to_text(), "theme|dark\nplace|\\\\.\\DISPLAY1|0.5|0|1|0.75\nproject|p-a\n");
        // 语言、静默省电、简短名、专用终端
        let mut c = Config { lang: Some(true), calm: true, ..Default::default() };
        c.set_name("wt-1", "缓存");
        c.set_chat("p-a", "claude", "t1:l1");
        assert_eq!(c.to_text(), "lang|en\nmotion|calm\nname|wt-1|缓存\nchat|p-a|claude|t1:l1\n");
    }

    #[test]
    fn unknown_lines_and_values_are_skipped_and_missing_items_take_defaults() {
        assert_eq!(Config::parse(""), Config::default());
        // 记事本存的带 BOM、换行是回车换行；认不出的行和缺了一个比例的位置跳过，其余照读
        let text = "\u{feff}theme|light\r\nnot a setting\r\nlang|fr\r\nplace|\\\\.\\DISPLAY1|0.1|0.2|0.9\r\nmotion|fast\r\n";
        assert_eq!(Config::parse(text), Config { theme: Some(false), ..Default::default() });
        let text = "theme|blue\nplace|\\\\.\\DISPLAY2|0.25|0|0.5|1\n";
        assert_eq!(Config::parse(text), Config { place: place(r"\\.\DISPLAY2", [0.25, 0.0, 0.5, 1.0]), ..Default::default() });
        // 主题只认 dark、light；位置要正好四个有限的数
        for bad in [
            "theme",
            "theme|Dark",
            "theme|",
            "place|\\\\.\\DISPLAY1",
            "place|\\\\.\\DISPLAY1|a|0|1|1",
            "place|\\\\.\\DISPLAY1|NaN|0|1|1",
            "place|\\\\.\\DISPLAY1|0|0|inf|1",
            "place|\\\\.\\DISPLAY1|0|0|1|1|1",
        ] {
            assert_eq!(Config::parse(bad), Config::default(), "{bad}");
        }
    }

    #[test]
    fn window_edges_become_fractions_of_the_work_area_and_back_to_whole_pixels() {
        // 主屏 1920x1080、任务栏在下：贴右缘的 580 宽全高窗口
        let work = (0, 0, 1920, 1040);
        let r = (1340, 0, 580, 1040);
        assert_eq!(to_frac(r, work), [1340.0 / 1920.0, 0.0, 1.0, 1.0]);
        assert_eq!(to_px(to_frac(r, work), work), r);
        // 工作区不从原点开始（任务栏在左、上），以及接在主屏左上方的副屏（坐标为负）：换过去再换回来不差一个像素
        for work in [(60, 40, 1980, 1080), (-1280, -200, 0, 824)] {
            let r = (work.0 + 333, work.1 + 17, 601, 777);
            assert_eq!(to_px(to_frac(r, work), work), r, "工作区 {work:?}");
        }
        // 那块显示器换了分辨率：按比例摆，四舍五入到整像素
        assert_eq!(to_px([0.5, 0.25, 0.75, 1.0], (0, 0, 1366, 728)), (683, 182, 342, 546));
    }

    #[test]
    fn settings_are_kept_in_config_txt_in_the_data_folder() {
        let dir = TempDir(temp_path());
        let data = dir.0.join("Deckline");
        // 还没保存过：默认设置
        assert_eq!(load(&data), Config::default());
        // 目录不在就建；写进 config.txt，读回来一样
        let first = Config { theme: Some(false), place: place(r"\\.\DISPLAY1", [0.6, 0.0, 1.0, 1.0]), ..Default::default() };
        save(&data, &first);
        assert_eq!(std::fs::read_to_string(data.join("config.txt")).unwrap_or_default(), first.to_text());
        assert_eq!(load(&data), first);
        // 写完不留临时文件
        assert!(!data.join("config.txt.tmp").exists());
        // 再存一次整个换掉
        let second = Config { theme: Some(true), ..first.clone() };
        save(&data, &second);
        assert_eq!(load(&data), second);
        // 写不了（数据目录的位置上是个文件）：不报错，什么都不改
        let blocked = dir.0.join("blocked");
        std::fs::write(&blocked, "x").unwrap();
        save(&blocked, &first);
        assert_eq!(std::fs::read_to_string(&blocked).unwrap(), "x");
        assert_eq!(load(&blocked), Config::default());
    }

    #[test]
    fn a_hand_edited_settings_file_in_another_encoding_still_keeps_its_groups() {
        let text = "theme|light
group|g1|1|0|游戏
member|p-1
project|p-2
";
        let want = Config::parse(text);
        assert_eq!(want.deck.groups().count(), 1);
        let utf16 = |be: bool| text.encode_utf16().flat_map(move |u| if be { u.to_be_bytes() } else { u.to_le_bytes() }).collect::<Vec<u8>>();
        // 带 BOM 的 UTF-8，和带 BOM 的 UTF-16（小端、大端）：原样读回
        for (name, bytes) in [("UTF-8 BOM", [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat()), ("UTF-16LE", [&[0xFF, 0xFE][..], &utf16(false)].concat()), ("UTF-16BE", [&[0xFE, 0xFF][..], &utf16(true)].concat())] {
            assert_eq!(Config::parse(&decode(&bytes)), want, "{name}");
        }
        // 别的编码（这里是 GBK 的「游戏」）：组名认不出，分组、成员、顺序和主题都还在
        let gbk = [&b"theme|light
group|g1|1|0|"[..], &[0xD3, 0xCE, 0xCF, 0xB7], b"
member|p-1
project|p-2
"].concat();
        let read = Config::parse(&decode(&gbk));
        assert_eq!(read.theme, want.theme);
        assert_eq!(read.deck.groups().map(|g| (&g.id, &g.members)).collect::<Vec<_>>(), want.deck.groups().map(|g| (&g.id, &g.members)).collect::<Vec<_>>());
        assert_eq!(read.deck.items.len(), want.deck.items.len());
    }

    #[test]
    fn settings_folder_is_the_one_after_data_or_deckline_under_appdata() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let appdata = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Deckline");
        assert_eq!(data_dir(&args(&["deckline", "--data", r"X:\deck-data"])), PathBuf::from(r"X:\deck-data"));
        assert_eq!(data_dir(&args(&["deckline", "--dump", "out.txt", "--data", "deck data"])), PathBuf::from("deck data"));
        assert_eq!(data_dir(&args(&["deckline"])), appdata);
        // --data 后面没有目录：照默认
        assert_eq!(data_dir(&args(&["deckline", "--data"])), appdata);
    }
}
