//! Claude 的 5 小时 / 每周额度：用 Claude Code 登录时存的 OAuth 凭证（账号目录里的 .credentials.json）调
//! api.anthropic.com/api/oauth/usage。这是非公开接口，字段可能变；拿不到就显示原因，不影响其他功能。
//!
//! 凭证过期由 Claude Code 自己刷新（它改写凭证文件；过期时在后台跑一次 claude，见 `accounts::refresh`），这里每次请求前重读文件、不自己刷新：
//! 刷新会换掉 refresh token，和正在运行的 Claude Code 抢着写凭证文件。
//!
//! 代理：先看环境变量，再看 ~/.claude/settings.json 的 env（Claude Code 走的就是它），都没有才用系统代理。
//! 反重力的额度接口（见 `agy`）也走这里的 HTTPS 请求。

use std::path::Path;

use windows::Win32::Networking::WinHttp::*;
use windows::core::*;

use crate::clock;
use crate::json::Json;

/// 一种额度
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Session,
    Week,
    /// 按模型单独计的周额度，带模型名
    WeekModel(String),
}

/// 一种额度用了百分之几、什么时候重置（Unix 秒）
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub kind: Kind,
    pub pct: f64,
    pub resets: Option<i64>,
}

/// 查一次额度的结果
#[derive(Clone, Debug, PartialEq)]
pub enum Fetch {
    Ok(Vec<Window>),
    /// 登录过期：后台刷新一次登录（见 `accounts::refresh`、`agy::refresh`）
    Expired,
    /// 没登录（没有凭证），或用的是 API Key
    NoLogin,
    /// 接口变了（地址没了、要求变了、返回的格式认不出）：要更新本程序才能读
    Changed(String),
    /// 网络、限流、服务端出错这类临时问题，过会儿自动重试
    Err(String),
}

impl Fetch {
    /// 这一种额度：查到了才有
    pub fn window(&self, kind: &Kind) -> Option<&Window> {
        match self {
            Fetch::Ok(ws) => ws.iter().find(|w| w.kind == *kind),
            _ => None,
        }
    }
}

/// 凭证文件里要用的：访问令牌、到期时刻（Unix 秒），和登录时的套餐名
pub struct Creds {
    token: String,
    expires: i64,
    pub plan: String,
}

/// 账号目录里存 OAuth 凭证的文件
pub const CREDS: &str = ".credentials.json";

/// 读账号目录 `dir` 里的凭证；没有、读不出或令牌是空的为空。
/// 登录被作废（如改了账号密码）后 Claude Code 把令牌改成空串、留着其他字段；拿空令牌查额度服务器回 429，会被当成限流一直重试
pub fn creds(dir: &Path) -> Option<Creds> {
    let j = Json::parse(&std::fs::read_to_string(dir.join(CREDS)).ok()?)?;
    let o = j.get("claudeAiOauth");
    let token = o.get("accessToken").str().filter(|t| !t.is_empty())?;
    let plan = plan_name(o.get("subscriptionType").str().unwrap_or(""), o.get("rateLimitTier").str().unwrap_or(""));
    Some(Creds { token: token.to_string(), expires: (o.get("expiresAt").num().unwrap_or(0.0) / 1000.0) as i64, plan })
}

/// 套餐名："max" + "default_claude_max_5x" → "Max 5x"
fn plan_name(sub: &str, tier: &str) -> String {
    let mut s = sub.to_string();
    if let Some(c) = s.get_mut(..1) {
        c.make_ascii_uppercase();
    }
    match tier.rsplit('_').next().filter(|x| x.len() > 1 && x.ends_with('x') && x[..x.len() - 1].chars().all(|c| c.is_ascii_digit())) {
        Some(m) => format!("{s} {m}"),
        None => s,
    }
}

/// 读额度接口的返回；认不出为空
fn parse(s: &str) -> Option<Vec<Window>> {
    parse_value(&Json::parse(s)?)
}

/// 读额度：`limits` 是新格式，带按模型计的周额度；没有时退回 `five_hour` / `seven_day`。一种都没有时为空
pub fn parse_value(j: &Json) -> Option<Vec<Window>> {
    let resets = |w: &Json| w.get("resets_at").str().and_then(clock::parse_iso);
    let mut v = Vec::new();
    for l in j.get("limits").arr() {
        let kind = match l.get("kind").str() {
            Some("session") => Kind::Session,
            Some("weekly_all") => Kind::Week,
            Some("weekly_scoped") => match l.get("scope").get("model").get("display_name").str() {
                Some(m) => Kind::WeekModel(m.to_string()),
                None => continue,
            },
            _ => continue,
        };
        if let Some(pct) = l.get("percent").num() {
            v.push(Window { kind, pct, resets: resets(l) });
        }
    }
    if v.is_empty() {
        for (k, kind) in [("five_hour", Kind::Session), ("seven_day", Kind::Week), ("seven_day_opus", Kind::WeekModel("Opus".into())), ("seven_day_sonnet", Kind::WeekModel("Sonnet".into()))] {
            let w = j.get(k);
            if let Some(p) = w.get("utilization").num() {
                v.push(Window { kind, pct: p, resets: resets(w) });
            }
        }
    }
    (!v.is_empty()).then_some(v)
}

/// 走哪个代理：原样返回（子进程的 HTTPS_PROXY 要带协议，WinHTTP 用时再去掉）；`claude_dir` 是 ~/.claude
pub fn proxy(claude_dir: &Path) -> Option<String> {
    const KEYS: [&str; 6] = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"];
    let from_env = KEYS.iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    let from_settings = || {
        let j = Json::parse(&std::fs::read_to_string(claude_dir.join("settings.json")).ok()?)?;
        KEYS.iter().find_map(|k| j.get("env").get(k).str().filter(|v| !v.is_empty()).map(str::to_string))
    };
    from_env.or_else(from_settings)
}

/// 用账号目录 `dir` 里凭证的账号查额度。阻塞，在后台线程里跑
pub fn fetch(dir: &Path, proxy: Option<&str>) -> Fetch {
    let Some(c) = creds(dir) else { return Fetch::NoLogin };
    if c.expires > 0 && c.expires < clock::now() {
        return Fetch::Expired;
    }
    let headers = format!("Authorization: Bearer {}\r\nanthropic-beta: oauth-2025-04-20\r\nAccept: application/json\r\n", c.token);
    match http("GET", "api.anthropic.com", "/api/oauth/usage", &headers, None, proxy) {
        Ok((200, body)) => parse(&body).map_or(Fetch::Changed("unrecognized response".into()), Fetch::Ok),
        Ok((401, _)) => Fetch::Expired,
        Ok((code @ (400 | 403 | 404 | 410), _)) => Fetch::Changed(format!("HTTP {code}")),
        Ok((code, _)) => Fetch::Err(format!("HTTP {code}")),
        Err(e) => Fetch::Err(e.message()),
    }
}

/// WinHTTP 句柄，离开作用域时关掉
struct H(*mut core::ffi::c_void);

impl Drop for H {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

/// 文字转成以 0 结尾的 UTF-16
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// 发一次 HTTPS 请求（`method` 是 GET 或 POST，`headers` 每行以 \r\n 结尾），返回状态码和正文（超过 2 MB 算出错）。
/// 有 `proxy` 时走它，否则用系统的自动代理。阻塞，在后台线程里跑
pub fn http(method: &str, host: &str, path: &str, headers: &str, body: Option<&[u8]>, proxy: Option<&str>) -> Result<(u32, String)> {
    unsafe {
        // WinHTTP 要 host:port，不带协议和末尾斜杠
        let p = proxy.map(|p| wide(p.split("://").last().unwrap_or(p).trim_end_matches('/')));
        let (access, pp) = match &p {
            Some(p) => (WINHTTP_ACCESS_TYPE_NAMED_PROXY, PCWSTR(p.as_ptr())),
            None => (WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null()),
        };
        let s = H(WinHttpOpen(w!("Deckline"), access, pp, PCWSTR::null(), 0));
        if s.0.is_null() {
            return Err(Error::from_thread());
        }
        WinHttpSetTimeouts(s.0, 10_000, 10_000, 15_000, 15_000)?;
        let (method, host, path) = (wide(method), wide(host), wide(path));
        let c = H(WinHttpConnect(s.0, PCWSTR(host.as_ptr()), 443, 0));
        if c.0.is_null() {
            return Err(Error::from_thread());
        }
        let r = H(WinHttpOpenRequest(c.0, PCWSTR(method.as_ptr()), PCWSTR(path.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE));
        if r.0.is_null() {
            return Err(Error::from_thread());
        }
        let headers: Vec<u16> = headers.encode_utf16().collect();
        let (ptr, len) = match body {
            Some(b) if !b.is_empty() => (Some(b.as_ptr() as *const core::ffi::c_void), b.len() as u32),
            _ => (None, 0),
        };
        WinHttpSendRequest(r.0, Some(&headers), ptr, len, len, 0)?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
        let (mut code, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut code as *mut _ as _), &mut size, std::ptr::null_mut())?;
        let mut resp = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let mut n = 0u32;
            WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n)?;
            if n == 0 {
                break;
            }
            if resp.len() + n as usize > 2 * 1024 * 1024 {
                return Err(Error::new(windows::Win32::Foundation::E_FAIL, "Response too large"));
            }
            resp.extend_from_slice(&buf[..n as usize]);
        }
        Ok((code, String::from_utf8_lossy(&resp).into_owned()))
    }
}

/// 最近 30 分钟同一周期的额度消耗速率（百分点/秒），至少需要 5 分钟样本。
pub fn burn_rate(samples: &[(i64, f64)], now: i64) -> Option<f64> {
    let s: Vec<_> = samples.iter().filter(|(t, _)| now - t <= 1800).collect();
    let (t0, t1) = (s.first()?.0, s.last()?.0);
    if t1 - t0 < 300 {
        return None;
    }
    let n = s.len() as f64;
    let mx = s.iter().map(|(t, _)| (t - t0) as f64).sum::<f64>() / n;
    let my = s.iter().map(|(_, p)| p).sum::<f64>() / n;
    let sxy: f64 = s.iter().map(|(t, p)| ((t - t0) as f64 - mx) * (p - my)).sum();
    let sxx: f64 = s.iter().map(|(t, _)| ((t - t0) as f64 - mx).powi(2)).sum();
    let k = sxy / sxx;
    (k.is_finite() && k >= 0.0).then_some(k)
}

/// 按最近用量走势估算 5 小时额度什么时候用完（Unix 秒）。
pub fn eta(samples: &[(i64, f64)], now: i64) -> Option<i64> {
    let k = burn_rate(samples, now).filter(|k| *k > 0.0)?;
    // 从最新一个点按斜率外推
    let last = samples.last()?;
    Some(last.0 + ((100.0 - last.1).max(0.0) / k) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_read_the_new_format_first_and_fall_back_to_the_old_fields() {
        let s = r#"{"five_hour":{"utilization":12.0,"resets_at":"2026-10-18T18:39:59.955083+00:00"},"seven_day":{"utilization":16.0,"resets_at":null},
            "limits":[{"kind":"session","percent":12,"resets_at":"2026-10-18T18:39:59.955083+00:00"},{"kind":"weekly_all","percent":16,"resets_at":"2026-10-23T06:59:59+00:00"},
            {"kind":"weekly_scoped","percent":3,"resets_at":null,"scope":{"model":{"id":null,"display_name":"Fable"}}},{"kind":"other","percent":1}]}"#;
        let v = parse(s).unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!(v[0], Window { kind: Kind::Session, pct: 12.0, resets: clock::parse_iso("2026-10-18T18:39:59Z") });
        assert_eq!(v[2].kind, Kind::WeekModel("Fable".into()));
        let old = parse(r#"{"five_hour":{"utilization":5,"resets_at":null},"seven_day":null}"#).unwrap();
        assert_eq!(old, vec![Window { kind: Kind::Session, pct: 5.0, resets: None }]);
        assert!(parse("{}").is_none());
        assert!(parse(r#"{"limits":[{"kind":"session","percent":null}]}"#).is_none());
        assert_eq!(plan_name("max", "default_claude_max_5x"), "Max 5x");
        assert_eq!(plan_name("pro", "default"), "Pro");
    }

    #[test]
    fn a_credentials_file_with_an_emptied_token_counts_as_not_signed_in() {
        let dir = crate::config::temp_path();
        std::fs::create_dir_all(&dir).unwrap();
        let file = |token: &str| format!(r#"{{"claudeAiOauth":{{"accessToken":"{token}","refreshToken":"","expiresAt":0,"subscriptionType":"max","rateLimitTier":"default_claude_max_20x"}}}}"#);
        std::fs::write(dir.join(CREDS), file("")).unwrap();
        assert!(creds(&dir).is_none());
        assert_eq!(fetch(&dir, None), Fetch::NoLogin);
        std::fs::write(dir.join(CREDS), file("sk-ant-oat01-x")).unwrap();
        assert_eq!(creds(&dir).map(|c| c.plan), Some("Max 20x".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_burn_rate_extrapolates_the_last_half_hour_and_skips_short_flat_or_old_samples() {
        // 每 2 分钟涨 1%，现在 50%：还要 100 分钟
        let s: Vec<(i64, f64)> = (0..10).map(|i| (i * 120, 41.0 + i as f64)).collect();
        assert_eq!(eta(&s, 1080), Some(1080 + 6000));
        assert_eq!(eta(&s[..2], 120), None);
        assert_eq!(eta(&[(0, 10.0), (600, 10.0)], 600), None);
        assert_eq!(eta(&s, 1080 + 3600), None);
    }
}
