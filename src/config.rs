//! 界面文字的语言：全部文字都经 `tr` 取，中英文各写一份。

use windows::Win32::Globalization::GetUserDefaultUILanguage;

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// 界面用英文（真）还是中文（假）
static EN: AtomicBool = AtomicBool::new(false);

/// 设定界面语言：`Some` 强制中文或英文，`None` 跟随系统界面语言
pub fn set_lang(en: Option<bool>) {
    // 主语言号在低 10 位，0x04 是中文
    EN.store(en.unwrap_or_else(|| (unsafe { GetUserDefaultUILanguage() } & 0x3FF) != 0x04), Relaxed);
}

/// 界面文字按当前语言取中文或英文
pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if EN.load(Relaxed) { en } else { zh }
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
}
