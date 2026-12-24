//! 界面语言只影响工作台显示，不改历史正文、发送内容或命令参数。
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool,Ordering};

#[cfg(not(test))]
static EN:AtomicBool=AtomicBool::new(false);

#[cfg(not(test))]
pub fn set(english:bool) { EN.store(english,Ordering::Relaxed); }
#[cfg(not(test))]
pub fn is_en()->bool { EN.load(Ordering::Relaxed) }

// 并行的窗口测试各自切换语言，不能让另一扇测试窗口半途换语言。
#[cfg(test)]
thread_local! { static EN:std::cell::Cell<bool>=const { std::cell::Cell::new(false) }; }
#[cfg(test)]
pub fn set(english:bool) { EN.set(english); }
#[cfg(test)]
pub fn is_en()->bool { EN.get() }

pub fn tr<'a>(zh:&'a str,en:&'a str)->&'a str { if is_en() { en } else { zh } }
