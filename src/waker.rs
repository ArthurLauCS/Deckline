//! VPS 定时唤醒：经固定密钥、固定主机指纹的受限 SSH 查服务器上 waker.py 的状态和各 Token 的账号额度，打开它的配置终端。
//! Token 只存在 VPS 上；数据目录下的 waker-ssh.json 记着主机、用户、密钥和 known_hosts 文件，有它才算配对了 VPS。

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::config::tr;
use crate::json::Json;
use crate::quota::{self, Kind, Window};
use crate::sys;

/// 配对文件的名字，放在数据目录下
pub const CONFIG: &str = "waker-ssh.json";

/// 数据目录 `data` 下有配对文件：VPS 接管定时唤醒，本机自动打卡停用
pub fn linked(data: &Path) -> bool {
    data.join(CONFIG).is_file()
}

/// 服务器上唤醒的状态
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// 存了 Token 或开了反重力；排程开着（没暂停）；下次执行的时刻（Unix 秒）
    pub configured: bool,
    pub enabled: bool,
    pub next: i64,
    /// 每个存着的 Claude Token 一项
    pub tokens: Vec<Run>,
    /// 反重力的唤醒：开着时才有
    pub agy: Option<Agy>,
    /// 服务器上的定时任务文件在不在
    pub cron: bool,
}

/// 一个 Token 最后一次执行：Token 末 4 位（只用来认出是哪一个）、结果、时刻
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub tail: String,
    pub result: String,
    pub at: Option<i64>,
}

/// 反重力的唤醒：VPS 上装没装 agy、用的模型、最后一次执行的结果和时刻
#[derive(Clone, Debug, PartialEq)]
pub struct Agy {
    pub installed: bool,
    pub model: String,
    pub result: String,
    pub at: Option<i64>,
}

impl Agy {
    /// 最后一次的结果码：没装 agy 时按 agy_missing 算
    pub fn last(&self) -> &str {
        if self.installed { &self.result } else { "agy_missing" }
    }

    /// 最后一次失败在模型已下线上（VPS 换用可用模型也没成）：「用量」页要给出诊断
    pub fn retired(&self) -> bool {
        self.last() == "invalid_model"
    }
}

/// 一次执行的结果算哪一种
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// 还没执行过
    None,
    /// 唤醒成功，或已有窗口不用唤醒
    Good,
    /// 失败（等下次计划）
    Bad,
}

/// 结果码算哪一种
pub fn outcome(result: &str) -> Outcome {
    match result {
        "" => Outcome::None,
        "sent" | "active_window" => Outcome::Good,
        _ => Outcome::Bad,
    }
}

/// 结果码的说法
pub fn result_label(result: &str) -> &'static str {
    match result {
        "sent" => tr("唤醒请求成功", "Wake request succeeded"),
        "active_window" => tr("已有窗口，未重新唤醒", "Skipped: window already active"),
        "egress_mismatch" => tr("出口 IP 不符，已阻止请求", "Blocked: unexpected egress IP"),
        "proxy_unavailable" => tr("ISP 代理不可用", "ISP proxy unavailable"),
        "usage_http_401" => tr("Token 无效或已过期", "Token invalid or expired"),
        "auth_required" => tr("需要登录", "Login required"),
        "agy_missing" => tr("未安装 agy", "agy not installed"),
        "invalid_model" => tr("模型已下线", "Model retired"),
        "" => tr("尚未执行", "Not run yet"),
        _ => tr("执行失败，等待下次计划", "Failed; awaiting next schedule"),
    }
}

impl Status {
    /// 读 `waker.py status` 的输出；格式不对为空
    fn parse(text: &str) -> Option<Status> {
        let j = Json::parse(text)?;
        let (Json::Bool(configured), Json::Bool(enabled)) = (j.get("configured"), j.get("enabled")) else { return None };
        let run = |tail: &Json, state: &Json| Run { tail: tail.str().unwrap_or("").into(), result: state.get("result").str().unwrap_or("").into(), at: state.get("at").num().map(|n| n as i64) };
        let tokens = match j.get("tokens") {
            Json::Arr(items) => items.iter().map(|t| run(t.get("tail"), t.get("state"))).collect(),
            _ if *configured => vec![run(j.get("token_tail"), j.get("state"))],
            _ => Vec::new(),
        };
        let a = j.get("antigravity");
        let agy = a.get("enabled").bool().then(|| Agy {
            installed: !matches!(a.get("installed"), Json::Bool(false)),
            model: a.get("model").str().unwrap_or("").into(),
            result: a.get("state").get("result").str().unwrap_or("").into(),
            at: a.get("state").get("at").num().map(|n| n as i64),
        });
        Some(Status { configured: *configured, enabled: *enabled, next: j.get("next_at").num()? as i64, tokens, agy, cron: !matches!(j.get("cron"), Json::Bool(false)) })
    }

    /// 有哪一项最后一次失败了（暂停、没存 Token 不算）
    pub fn failing(&self) -> bool {
        self.enabled && (self.tokens.iter().any(|t| outcome(&t.result) == Outcome::Bad) || self.agy.as_ref().is_some_and(|a| outcome(a.last()) == Outcome::Bad))
    }
}

/// VPS 上一个 Token 的账号：末 4 位、查询结果、邮箱、套餐、额度、额度接口的 HTTP 状态
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    pub tail: String,
    pub result: String,
    pub email: String,
    pub plan: String,
    pub quota: Option<Vec<Window>>,
    pub usage_status: String,
}

impl Identity {
    /// 查到了有效额度（5 小时或周额度带着重置时间）：才单独显示一张 VPS 账号卡
    pub fn has_usage(&self) -> bool {
        self.usage_status == "200" && self.quota.as_ref().is_some_and(|ws| ws.iter().any(|w| matches!(w.kind, Kind::Session | Kind::Week) && w.pct.is_finite() && w.resets.is_some()))
    }

    /// 读 `waker.py profile` 的输出：每个 Token 一项；出口不符、没存 Token 时服务器给空列表。格式不对为空
    fn parse_all(text: &str) -> Option<Vec<Identity>> {
        let j = Json::parse(text)?;
        let Json::Arr(items) = j.get("accounts") else { return None };
        items
            .iter()
            .map(|j| {
                Some(Identity {
                    tail: j.get("tail").str().unwrap_or("").into(),
                    result: j.get("result").str()?.into(),
                    email: j.get("email").str().unwrap_or("").into(),
                    plan: j.get("plan").str().unwrap_or("").into(),
                    quota: quota::parse_value(j.get("usage")),
                    usage_status: j.get("usage_status").str().unwrap_or("").into(),
                })
            })
            .collect()
    }
}

/// 照配对文件拼好连 VPS 的 ssh 命令，`action` 是服务器端允许的动作（status、profile、configure）。
/// 不读用户自己的 SSH 配置：这条连接只用专用密钥、专用 known_hosts 和服务器端的受限命令。配对文件不对时返回原因
fn ssh(data: &Path, action: &str) -> Result<Command, String> {
    let err = || tr("请检查 waker-ssh.json 的 VPS 和 SSH 密钥配置", "Check VPS and SSH keys in waker-ssh.json").to_string();
    let j = Json::parse(&std::fs::read_to_string(data.join(CONFIG)).map_err(|_| err())?).ok_or_else(err)?;
    let (host, user) = (j.get("host").str().ok_or_else(err)?, j.get("user").str().ok_or_else(err)?);
    let valid = |s: &str| s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric) && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    let (identity, known) = (j.get("identity_file").str().ok_or_else(err)?, j.get("known_hosts_file").str().ok_or_else(err)?);
    if !valid(host) || !valid(user) || !Path::new(identity).is_file() || !Path::new(known).is_file() {
        return Err(err());
    }
    let mut c = Command::new("ssh.exe");
    c.args(["-F", "NUL", "-i", identity, "-o", &format!("UserKnownHostsFile={known}"), "-o", "StrictHostKeyChecking=yes", "-o", "IdentitiesOnly=yes", "-o", "BatchMode=yes"]);
    c.args(["-o", "ConnectTimeout=8", "-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=1", if action == "configure" { "-tt" } else { "-T" }, &format!("{user}@{host}"), action]);
    Ok(c)
}

/// 在 VPS 上跑一个受限动作，最多等 `secs` 秒，返回它的标准输出；连不上、超时、失败时返回原因
fn request(data: &Path, action: &str, secs: u64) -> Result<String, String> {
    let unavailable = || tr("VPS 暂时无法连接（不影响服务器定时任务）", "VPS unreachable; its schedule runs independently").to_string();
    let ran = sys::run(&mut ssh(data, action)?, None, Duration::from_secs(secs)).map_err(|_| unavailable())?;
    if ran.ok { Ok(ran.out) } else { Err(unavailable()) }
}

/// 查服务器上唤醒的状态。阻塞，在后台线程里跑
pub fn fetch(data: &Path) -> Result<Status, String> {
    Status::parse(&request(data, "status", 20)?).ok_or_else(|| tr("VPS 状态格式不正确", "Invalid VPS status format").into())
}

/// 查 VPS 上各 Token 的账号和额度。阻塞（服务器要逐个调接口），在后台线程里跑
pub fn identity(data: &Path) -> Result<Vec<Identity>, String> {
    Identity::parse_all(&request(data, "profile", 90)?).ok_or_else(|| tr("VPS 账号资料格式不正确", "Invalid VPS profile format").into())
}

/// 开一个终端窗口进 VPS 上 waker.py 的配置菜单（存 Token、暂停、开关反重力），不等它关
pub fn configure(data: &Path) -> Result<(), String> {
    ssh(data, "configure")?.creation_flags(sys::CREATE_NEW_CONSOLE).spawn().map(|_| ()).map_err(|_| tr("无法打开 SSH 设置窗口", "Cannot open SSH settings").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_lists_every_token_and_the_antigravity_model_and_reads_old_servers() {
        let s = Status::parse(
            r#"{"configured":true,"enabled":true,"next_at":1,"token_tail":"Ab12","state":{},
            "tokens":[{"tail":"Ab12","state":{"result":"sent","at":1792450801}},{"tail":"Cd34","state":{}}],
            "antigravity":{"enabled":true,"installed":true,"model":"gemini-4-hydrogen-low","state":{"result":"invalid_model","at":1792450801}}}"#,
        )
        .unwrap();
        assert_eq!(s.tokens.iter().map(|t| (t.tail.as_str(), outcome(&t.result))).collect::<Vec<_>>(), [("Ab12", Outcome::Good), ("Cd34", Outcome::None)]);
        let agy = s.agy.as_ref().unwrap();
        assert_eq!((agy.model.as_str(), result_label(agy.last())), ("gemini-4-hydrogen-low", "模型已下线"));
        assert!(s.failing());
        // 旧版服务器只有 token_tail / state，没有 cron 和反重力
        let old = Status::parse(r#"{"configured":true,"enabled":true,"next_at":1792537200,"state":{"result":"sent","at":1792450801}}"#).unwrap();
        assert_eq!((old.tokens.len(), old.cron, old.agy.is_none(), old.failing()), (1, true, true, false));
        assert!(Status::parse(r#"{"error":"unauthorized"}"#).is_none());
        assert!(Status::parse(r#"{"configured":"true","enabled":true,"next_at":1}"#).is_none());
        // 暂停时不算失败；没装 agy 算失败
        let paused = Status::parse(r#"{"configured":true,"enabled":false,"next_at":1,"tokens":[{"tail":"x","state":{"result":"request_failed"}}]}"#).unwrap();
        assert!(!paused.failing());
        let missing = Status::parse(r#"{"configured":true,"enabled":true,"next_at":1,"tokens":[],"antigravity":{"enabled":true,"installed":false,"state":{}}}"#).unwrap();
        assert!(missing.failing());
    }

    #[test]
    fn a_vps_account_card_needs_usage_with_a_reset_time() {
        let one = |item: &str| Identity::parse_all(&format!(r#"{{"result":"ok","accounts":[{item}]}}"#)).unwrap().remove(0);
        let p = one(r#"{"result":"no_profile_scope","tail":"Ab12"}"#);
        assert!(p.email.is_empty() && !p.has_usage());
        let json = r#"{"result":"ok","email":"test@example.com","usage_status":"200","usage":{"five_hour":{"utilization":0,"resets_at":"2026-10-20T04:00:00Z"}}}"#;
        assert!(one(json).has_usage());
        assert!(!one(&json.replace("\"200\"", "\"403\"")).has_usage());
        assert!(!one(&json.replace("\"2026-10-20T04:00:00Z\"", "null")).has_usage());
        assert!(Identity::parse_all(r#"{"result":"egress_mismatch","accounts":[]}"#).unwrap().is_empty());
        assert!(Identity::parse_all(r#"{"result":"ok"}"#).is_none());
    }
}
