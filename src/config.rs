//! 界面文字的语言；本地设置（手动选的主题、记住的窗口位置）的结构、读写与换算；命令行参数的取值和设置放在哪个目录。
//! 全部界面文字都经 `tr` 取，中英文各写一份。
//! 设置存在数据目录下的 config.txt 里，每行一个键和值，中间一个竖线：`theme|dark` 或 `theme|light`；
//! `place|设备名|左|上|右|下`，是窗口四条边在那块显示器工作区里的比例；之后是项目编排的几种行（写法见 `deck`）。
//! 键名和值的写法发布后不再改。这里不碰窗口；设置文件之外的文件不读不写。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Globalization::GetUserDefaultUILanguage;

use crate::deck::Deck;

/// 界面用英文（真）还是中文（假）
static EN: AtomicBool = AtomicBool::new(false);

/// 设置文件的名字，放在数据目录下
const FILE: &str = "config.txt";
/// 写设置时先写到这个临时文件
const TEMP_FILE: &str = "config.txt.tmp";

/// 显示器的工作区（能放窗口的区域）：左、上、右、下，像素
pub type WorkArea = (i32, i32, i32, i32);

/// 设定界面语言：`Some` 强制中文或英文，`None` 跟随系统界面语言
pub fn set_lang(en: Option<bool>) {
    // 主语言号在低 10 位，0x04 是中文
    EN.store(en.unwrap_or_else(|| (unsafe { GetUserDefaultUILanguage() } & 0x3FF) != 0x04), Relaxed);
}

/// 界面文字按当前语言取中文或英文
pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if EN.load(Relaxed) { en } else { zh }
}

/// 本地设置。没有手动切换过主题、没有拖动过窗口时，对应的项为空，文件里也没有那一行
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    /// 手动选的主题：真为暗色；为空时跟随系统
    pub theme: Option<bool>,
    /// 记住的窗口位置
    pub place: Option<Place>,
    /// 项目编排（顶层顺序、分组、折叠）；没有编排过时为空，项目照 Orca 的顺序平铺
    pub deck: Deck,
}

/// 记住的窗口位置：所在显示器的设备名（如 `\\.\DISPLAY1`），和窗口左、上、右、下四条边在它工作区里的比例
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub mon: String,
    pub frac: [f32; 4],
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
                ("place", _) => {
                    let mut parts = value.split('|');
                    let mon = parts.next().unwrap_or_default();
                    // 设备名之后要正好四个有限的数
                    let frac: Option<Vec<f32>> = parts.map(|v| v.parse().ok().filter(|f: &f32| f.is_finite())).collect();
                    if let Some(Ok(frac)) = frac.map(<[f32; 4]>::try_from) {
                        c.place = Some(Place { mon: mon.into(), frac });
                    }
                }
                _ => {}
            }
        }
        c.deck.finish_reading();
        c
    }

    /// 把设置写成配置文件的文字：只写手动选过的主题、记住过的位置和编排过的项目；用 `parse` 读回来与原来相等
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if let Some(dark) = self.theme {
            s += if dark { "theme|dark\n" } else { "theme|light\n" };
        }
        if let Some(Place { mon, frac: [l, t, r, b] }) = &self.place {
            s += &format!("place|{mon}|{l}|{t}|{r}|{b}\n");
        }
        s + &self.deck.to_text()
    }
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

/// 把设置写进数据目录 `dir` 下的设置文件：目录不在就建，写不了时不报错。
/// 先写到旁边的临时文件、落到盘上，再整个换过去：写到一半断电、崩溃时，原来的设置文件还是完整的
pub fn save(dir: &Path, cfg: &Config) {
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(TEMP_FILE);
    let written = std::fs::File::create(&tmp).and_then(|mut f| f.write_all(cfg.to_text().as_bytes()).and_then(|()| f.sync_all()));
    if written.is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(FILE));
    }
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
        // 语言是全局状态，同一个用例里顺序检查，避免并行测试互相覆盖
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
            Config { theme: Some(true), place: place(r"\\.\DISPLAY1", [0.5, 0.0, 1.0, 1.0]), deck: arranged },
        ];
        for c in samples {
            assert_eq!(Config::parse(&c.to_text()), c);
        }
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
        assert_eq!(Config { theme: Some(true), place: at, deck }.to_text(), "theme|dark\nplace|\\\\.\\DISPLAY1|0.5|0|1|0.75\nproject|p-a\n");
    }

    #[test]
    fn unknown_lines_and_values_are_skipped_and_missing_items_take_defaults() {
        assert_eq!(Config::parse(""), Config::default());
        // 记事本存的带 BOM、换行是回车换行；认不出的行和缺了一个比例的位置跳过，其余照读
        let text = "\u{feff}theme|light\r\nnot a setting\r\nlang|en\r\nplace|\\\\.\\DISPLAY1|0.1|0.2|0.9\r\n";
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
        assert!(!data.join(TEMP_FILE).exists());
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
