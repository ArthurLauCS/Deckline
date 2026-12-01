//! Deckline 和 `deckline` 命令行小程序之间的约定：管道名，请求和回复各一行 JSON 的写法和读法。
//! Deckline 和命令行小程序（`src/bin/deckline-cli.rs`）都编进这个文件，改一处两边一起变。

use crate::json::{Json, quote};

/// 管道名：带当前用户名，同一台机器上不同用户的 Deckline 各用各的
pub fn pipe_name() -> String {
    format!(r"\\.\pipe\deckline-{}", std::env::var("USERNAME").unwrap_or_default())
}

/// 命令行小程序发的请求：命令行参数和当前目录，一行，不带换行
#[allow(dead_code, reason = "只有命令行小程序发请求")]
pub fn request(args: &[String], cwd: &str) -> String {
    let args: Vec<String> = args.iter().map(|a| quote(a)).collect();
    format!("{{\"args\":[{}],\"cwd\":{}}}", args.join(","), quote(cwd))
}

/// Deckline 的回复：成功与否和要打印的话，一行，不带换行
#[allow(dead_code, reason = "只有 Deckline 回复")]
pub fn reply(ok: bool, text: &str) -> String {
    format!("{{\"ok\":{ok},\"text\":{}}}", quote(text))
}

/// 读回复；认不出时为空
#[allow(dead_code, reason = "只有命令行小程序读回复")]
pub fn read_reply(line: &str) -> Option<(bool, String)> {
    let j = Json::parse(line.trim())?;
    Some((j.get("ok").bool(), j.get("text").str()?.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_reads_back_and_a_request_carries_the_arguments_and_directory() {
        assert_eq!(read_reply(&reply(true, "已隐藏 \"x\"\n第二行")), Some((true, "已隐藏 \"x\"\n第二行".into())));
        assert_eq!(read_reply(&reply(false, "")), Some((false, String::new())));
        assert_eq!(read_reply("not json"), None);
        let req = request(&["name".into(), "缓存 \"层\"".into()], r"C:\src\a");
        assert!(!req.contains('\n'));
        let j = Json::parse(&req).unwrap();
        assert_eq!(j.get("args").arr().iter().filter_map(Json::str).collect::<Vec<_>>(), ["name", "缓存 \"层\""]);
        assert_eq!(j.get("cwd").str(), Some(r"C:\src\a"));
        assert!(pipe_name().starts_with(r"\\.\pipe\deckline-"));
    }
}
