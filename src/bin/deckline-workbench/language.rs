//! 界面语言只影响工作台显示，不改历史正文、发送内容或命令参数。
use std::sync::atomic::{AtomicBool,Ordering};

static EN:AtomicBool=AtomicBool::new(false);

pub fn set(english:bool) { EN.store(english,Ordering::Relaxed); }
pub fn is_en()->bool { EN.load(Ordering::Relaxed) }
pub fn tr<'a>(zh:&'a str,en:&'a str)->&'a str { if is_en() { en } else { zh } }
