//! 界面语言。工作台自己写的字都跟着它，包括发给 AI 的团队说明。用户写的字、AI 的回复和命令参数不动。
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

/// 英文里一个和几个写法不同，中文都一样。
#[allow(dead_code)]
pub fn many<'a>(n:usize,zh:&'a str,one:&'a str,more:&'a str)->&'a str { tr(zh,if n==1 { one } else { more }) }

/// 钩子和小工具是客户端拉起的单独进程，没有界面，语言照工作台存下的设置。
#[allow(dead_code)]
pub fn load() {
    if let Some(text)=crate::style::settings_path().and_then(|p|std::fs::read_to_string(p).ok()) { set(text.lines().any(|l|l=="language|en")); }
}
