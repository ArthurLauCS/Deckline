//! 反重力（Antigravity CLI）：本机账号的邮箱、套餐和 Gemini 的 5 小时 / 周额度，登录过期时静默刷新，
//! 以及每个对话归哪个工作目录（给 `tokens` 把对话记录归到项目）。
//! - 只读 Windows 凭据管理器里的新版 unified 和旧版凭证，刷新交给官方 CLI。
//! - 对话的工作目录在 ~/.gemini/antigravity-cli/conversation_summaries.db：用 Windows 自带的 winsqlite3.dll 只读打开，不引入依赖。

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{PCSTR, PCWSTR, s, w};

use crate::clock;
use crate::json::Json;
use crate::quota::{self, Fetch, Kind, Window};
use crate::sys;

/// 反重力的数据目录：~/.gemini/antigravity-cli
pub fn dir(home: &Path) -> PathBuf {
    home.join(".gemini").join("antigravity-cli")
}

/// 本机反重力账号：邮箱、套餐、额度
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub email: String,
    pub plan: String,
    pub quota: Fetch,
}

impl Default for Account {
    fn default() -> Self {
        Account { email: String::new(), plan: String::new(), quota: Fetch::NoLogin }
    }
}

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
const SQLITE_OPEN_NOMUTEX: c_int = 0x0000_8000;

/// winsqlite3.dll 里用到的几个函数
struct SqliteApi {
    open_v2: unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int,
    busy_timeout: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    prepare_v2: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int,
    step: unsafe extern "C" fn(*mut c_void) -> c_int,
    column_text: unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char,
    finalize: unsafe extern "C" fn(*mut c_void) -> c_int,
    close: unsafe extern "C" fn(*mut c_void) -> c_int,
}

/// 模块 `m` 里的函数 `name`，当作函数指针类型 `F` 用（`F` 要和它真实的签名一致）；没有这个函数时为空
unsafe fn sym<F: Copy>(m: HMODULE, name: PCSTR) -> Option<F> {
    let f = unsafe { GetProcAddress(m, name) }?;
    // 函数指针一样大，按位换成要的类型
    Some(unsafe { std::mem::transmute_copy::<unsafe extern "system" fn() -> isize, F>(&f) })
}

/// 第一次用时载入 winsqlite3.dll；系统里没有时为空
fn sqlite() -> Option<&'static SqliteApi> {
    static API: OnceLock<Option<SqliteApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let m = LoadLibraryW(w!("winsqlite3.dll")).ok()?;
        Some(SqliteApi {
            open_v2: sym(m, s!("sqlite3_open_v2"))?,
            busy_timeout: sym(m, s!("sqlite3_busy_timeout"))?,
            prepare_v2: sym(m, s!("sqlite3_prepare_v2"))?,
            step: sym(m, s!("sqlite3_step"))?,
            column_text: sym(m, s!("sqlite3_column_text"))?,
            finalize: sym(m, s!("sqlite3_finalize"))?,
            close: sym(m, s!("sqlite3_close"))?,
        })
    })
    .as_ref()
}

/// `"file:///C:/WorkFile/My%20App"` → `"C:\\WorkFile\\My App"`
fn uri_to_path(uri: &str) -> String {
    let s = uri.strip_prefix("file:///").or_else(|| uri.strip_prefix("file://")).unwrap_or(uri);
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(if b[i] == b'/' { b'\\' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).trim_end_matches('\\').to_string()
}

/// 一行对话摘要里要用的：对话编号、第一个工作目录、父对话编号（子 agent 才有）
struct Summary {
    id: String,
    workspace: String,
    parent: String,
}

/// 只读查 conversation_summaries.db 里的全部对话摘要；库不在、打不开时为空
fn summaries(agy_dir: &Path) -> Vec<Summary> {
    let db_path = agy_dir.join("conversation_summaries.db");
    let (Some(api), true) = (sqlite(), db_path.is_file()) else { return Vec::new() };
    let Ok(cpath) = CString::new(db_path.to_string_lossy().as_bytes()) else { return Vec::new() };
    let mut out = Vec::new();
    unsafe {
        let mut db: *mut c_void = std::ptr::null_mut();
        if (api.open_v2)(cpath.as_ptr(), &mut db, SQLITE_OPEN_READONLY | SQLITE_OPEN_NOMUTEX, std::ptr::null()) != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                (api.close)(db);
            }
            return out;
        }
        (api.busy_timeout)(db, 200);
        let sql = c"SELECT conversation_id, workspace_uris, parent_conversation_id FROM conversation_summaries";
        let mut stmt: *mut c_void = std::ptr::null_mut();
        if (api.prepare_v2)(db, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) == SQLITE_OK && !stmt.is_null() {
            let col = |idx: c_int| -> String {
                let p = (api.column_text)(stmt, idx);
                if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
            };
            while (api.step)(stmt) == SQLITE_ROW {
                let workspace = Json::parse(&col(1)).and_then(|j| j.arr().first().and_then(|v| v.str()).map(uri_to_path)).unwrap_or_default();
                out.push(Summary { id: col(0), workspace, parent: col(2) });
            }
            (api.finalize)(stmt);
        }
        (api.close)(db);
    }
    out
}

/// 对话编号 → 工作目录：子 agent 没写工作目录时继承父对话的（最多往上找 8 层），再用 history.jsonl 补漏
pub fn workspace_map(agy_dir: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut parents = HashMap::new();
    for r in summaries(agy_dir) {
        if !r.workspace.is_empty() {
            map.insert(r.id.clone(), r.workspace);
        }
        if !r.parent.is_empty() {
            parents.insert(r.id, r.parent);
        }
    }
    for (id, first) in &parents {
        let mut p = first;
        for _ in 0..8 {
            if map.contains_key(id) {
                break;
            }
            if let Some(ws) = map.get(p).cloned() {
                map.insert(id.clone(), ws);
                break;
            }
            match parents.get(p) {
                Some(next) => p = next,
                None => break,
            }
        }
    }
    for line in std::fs::read_to_string(agy_dir.join("history.jsonl")).unwrap_or_default().lines().filter(|l| l.contains("conversationId")) {
        let Some(j) = Json::parse(line) else { continue };
        if let (Some(cid), Some(ws)) = (j.get("conversationId").str(), j.get("workspace").str())
            && !cid.is_empty()
            && !ws.is_empty()
        {
            map.entry(cid.to_string()).or_insert_with(|| ws.to_string());
        }
    }
    map
}

/// 凭据管理器里的反重力凭证：邮箱、访问令牌、到期时刻（Unix 秒）
struct Creds {
    email: String,
    token: String,
    expires: i64,
}

/// 读凭据管理器里的反重力凭证；没登录、读不出为空
fn read_creds() -> Option<Creds> {
    let targets = [w!("gemini:antigravity"), w!("gemini:antigravity-unified")];
    choose_creds(targets.into_iter().filter_map(read_target), clock::now())
}

fn choose_creds(items: impl Iterator<Item=Creds>, now: i64) -> Option<Creds> {
    // 已知有效 > 未标到期时间 > 已过期。同等条件下 max_by_key 取排在后面的新版。
    items.max_by_key(|c| (c.expires > now + 30, c.expires == 0, c.expires))
}

fn read_target(target: PCWSTR) -> Option<Creds> {
    let mut ptr: *mut CREDENTIALW = std::ptr::null_mut();
    if unsafe { CredReadW(target, CRED_TYPE_GENERIC, Some(0), &mut ptr) }.is_err() || ptr.is_null() {
        return None;
    }
    let raw = unsafe {
        let c = &*ptr;
        let blob = if c.CredentialBlob.is_null() { &[][..] } else { std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize) };
        let s = String::from_utf8_lossy(blob).into_owned();
        CredFree(ptr as *const c_void);
        s
    };
    let j = Json::parse(&raw)?;
    let tok = j.get("token");
    Some(Creds {
        email: j.get("id_token_email").str().unwrap_or("").to_string(),
        token: tok.get("access_token").str().filter(|s| !s.trim().is_empty())?.to_string(),
        expires: tok.get("expiry").str().and_then(clock::parse_iso).unwrap_or(0),
    })
}

/// 一个额度桶用了百分之几、什么时候重置。Protobuf 的 JSON 省略 0 值：有 resetTime 却没有 remainingFraction 就是剩 0、用了 100%
fn bucket_usage(b: &Json) -> Option<(f64, Option<i64>)> {
    let reset = b.get("resetTime").str();
    let rem = b.get("remainingFraction").num().or(reset.map(|_| 0.0))?;
    Some(((1.0 - rem).clamp(0.0, 1.0) * 100.0, reset.and_then(clock::parse_iso)))
}

/// 从 getUserQuotaSummary 里只取反重力自己的 Gemini 5 小时和周额度（不算第三方模型池）
fn parse_summary(text: &str) -> Vec<Window> {
    let Some(root) = Json::parse(text) else { return Vec::new() };
    let (mut five, mut week) = (None, None);
    for b in root.get("summary").get("response").get("groups").arr().iter().flat_map(|g| g.get("buckets").arr()) {
        match b.get("bucketId").str() {
            Some("gemini-5h") => five = bucket_usage(b),
            Some("gemini-weekly") => week = bucket_usage(b),
            _ => {}
        }
    }
    [(five, Kind::Session), (week, Kind::Week)].into_iter().filter_map(|(u, kind)| u.map(|(pct, resets)| Window { kind, pct, resets })).collect()
}

/// 汇总接口不可用时的兜底：retrieveUserQuota 里 gemini-* 各池用得最多的那个当 5 小时额度
fn parse_buckets(text: &str) -> Vec<Window> {
    let j = Json::parse(text).unwrap_or(Json::Null);
    let worst = j.get("buckets").arr().iter().filter(|b| b.get("modelId").str().is_some_and(|m| m.starts_with("gemini-"))).filter_map(bucket_usage).max_by(|a, b| a.0.total_cmp(&b.0));
    worst.into_iter().map(|(pct, resets)| Window { kind: Kind::Session, pct, resets }).collect()
}

// 工作台只展示明确标注周期的额度，省去套餐查询和按模型猜测窗口的兜底。
#[allow(dead_code)] // 仅工作台调用，主程序还要读取账号和套餐。
pub fn quota_summary(proxy: Option<&str>) -> Fetch {
    let Some(c) = read_creds() else { return Fetch::NoLogin };
    if c.expires > 0 && c.expires <= clock::now() + 30 { return Fetch::Expired }
    summary(&c.token, proxy)
}

fn summary(token: &str, proxy: Option<&str>) -> Fetch {
    let get = headers(token);
    match quota::http("GET", "aicode.googleapis.com", "/v1alpha/remote:getUserQuotaSummary", &get, None, proxy) {
        Ok((200, body)) => match parse_summary(&body) {
            ws if ws.is_empty() => Fetch::Changed("empty summary".into()),
            ws => Fetch::Ok(ws),
        },
        Ok((401, _)) => Fetch::Expired,
        Ok((code, _)) => Fetch::Err(format!("HTTP {code}")),
        Err(e) => Fetch::Err(e.message()),
    }
}

fn headers(token: &str) -> String {
    format!("Authorization: Bearer {token}\r\nUser-Agent: antigravity/1.5.31 windows/amd64\r\n")
}

/// 读本机反重力账号（邮箱、套餐、Gemini 额度）。阻塞，在后台线程里跑
pub fn fetch(proxy: Option<&str>) -> Account {
    let Some(c) = read_creds() else { return Account::default() };
    let mut acct = Account { email: c.email, plan: String::new(), quota: Fetch::Err(String::new()) };
    if c.expires > 0 && c.expires <= clock::now() + 30 {
        acct.quota = Fetch::Expired;
        return acct;
    }
    let post = format!("{}Content-Type: application/json\r\n", headers(&c.token));
    let ccpa = "daily-cloudcode-pa.googleapis.com";
    let mut project = "aicode-consumers".to_string();
    match quota::http("POST", ccpa, "/v1internal:loadCodeAssist", &post, Some(br#"{"metadata":{"ideType":"ANTIGRAVITY"}}"#), proxy) {
        Ok((200, body)) => {
            let j = Json::parse(&body).unwrap_or(Json::Null);
            let tier = j.get("paidTier").get("name").str().or_else(|| j.get("currentTier").get("name").str()).unwrap_or("");
            acct.plan = tier.strip_prefix("Google ").unwrap_or(tier).trim().to_string();
            if let Some(p) = j.get("cloudaicompanionProject").str().filter(|s| !s.is_empty()) {
                project = p.to_string();
            }
        }
        Ok((401, _)) => {
            acct.quota = Fetch::Expired;
            return acct;
        }
        Ok((code, _)) => {
            acct.quota = Fetch::Err(format!("HTTP {code}"));
            return acct;
        }
        Err(e) => {
            acct.quota = Fetch::Err(e.message());
            return acct;
        }
    }
    // 先查汇总（同时有 gemini-5h 和 gemini-weekly 及重置时间）。不用 fetchQuotaStatus：它对 gemini 池总是返回剩 1，界面会一直是 0%
    match summary(&c.token, proxy) {
        result @ (Fetch::Ok(_) | Fetch::Expired) => {
            acct.quota = result;
            return acct;
        }
        _ => {}
    }
    acct.quota = match quota::http("POST", ccpa, "/v1internal:retrieveUserQuota", &post, Some(format!(r#"{{"project":"{project}"}}"#).as_bytes()), proxy) {
        Ok((200, body)) => match parse_buckets(&body) {
            ws if ws.is_empty() => Fetch::Changed("empty quota".into()),
            ws => Fetch::Ok(ws),
        },
        Ok((401, _)) => Fetch::Expired,
        Ok((code, _)) => Fetch::Err(format!("HTTP {code}")),
        Err(e) => Fetch::Err(e.message()),
    };
    acct
}

/// agy.exe 在哪：装在 %LOCALAPPDATA%\agy\bin 下的优先，否则交给 PATH
fn exe() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(|a| PathBuf::from(a).join(r"agy\bin\agy.exe")).filter(|p| p.is_file()).unwrap_or_else(|| "agy.exe".into())
}

/// 静默跑一次 `agy models`：官方 CLI 会刷新凭据管理器里的访问令牌（不耗模型额度）。最多等 30 秒，阻塞，在后台线程里跑
pub fn refresh(proxy: Option<&str>) {
    let mut c = Command::new(exe());
    c.arg("models");
    if let Some(p) = proxy {
        c.env("HTTPS_PROXY", p);
    }
    let _ = sys::run(&mut c, None, Duration::from_secs(30));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefer_usable_credentials_then_later_expiry_and_unified_on_ties() {
        let selected = |a,b| {
            let creds = [a,b].into_iter().enumerate().map(|(i,expires)|Creds { email:String::new(),token:i.to_string(),expires });
            choose_creds(creds,100).unwrap().token
        };
        assert_eq!(selected(80,200),"1");
        assert_eq!(selected(300,200),"0");
        assert_eq!(selected(300,300),"1");
        assert_eq!(selected(0,120),"0");
        assert_eq!(selected(0,200),"1");
        assert_eq!(selected(90,80),"0");
    }

    #[test]
    fn file_uris_decode_to_windows_paths() {
        assert_eq!(uri_to_path("file:///C:/WorkFile/CodeBase/App"), r"C:\WorkFile\CodeBase\App");
        assert_eq!(uri_to_path("file:///C:/My%20Folder/App/"), r"C:\My Folder\App");
    }

    #[test]
    fn only_the_gemini_buckets_count_and_an_omitted_fraction_means_used_up() {
        let s = r#"{"summary":{"response":{"groups":[
            {"buckets":[{"bucketId":"gemini-weekly","remainingFraction":0.95,"resetTime":"2026-12-03T07:02:40Z"},{"bucketId":"gemini-5h","remainingFraction":0.83,"resetTime":"2026-11-26T12:02:40Z"}]},
            {"buckets":[{"bucketId":"3p-weekly","remainingFraction":0.2},{"bucketId":"3p-5h","remainingFraction":0.1}]}]}}}"#;
        let ws = parse_summary(s);
        assert_eq!(ws.iter().map(|w| (w.kind.clone(), w.pct.round())).collect::<Vec<_>>(), [(Kind::Session, 17.0), (Kind::Week, 5.0)]);
        assert!(ws.iter().all(|w| w.resets.is_some()));
        assert!(parse_summary(r#"{"summary":{"response":{"groups":[{"buckets":[{"bucketId":"3p-weekly","remainingFraction":0.5}]}]}}}"#).is_empty());
        let used = parse_summary(r#"{"summary":{"response":{"groups":[{"buckets":[{"bucketId":"gemini-5h","resetTime":"2026-11-26T12:02:40Z"}]}]}}}"#);
        assert_eq!(used[0].pct, 100.0);
        assert!(parse_summary(r#"{"summary":{"response":{"groups":[{"buckets":[{"bucketId":"gemini-5h"}]}]}}}"#).is_empty());
        let b = r#"{"buckets":[{"modelId":"gemini-4-neon","remainingFraction":0.4,"resetTime":"2026-11-26T12:02:40Z"},
            {"modelId":"gemini-4-argon","resetTime":"2026-11-26T12:02:40Z"},{"modelId":"claude-opus","resetTime":"2026-11-26T12:02:40Z"}]}"#;
        assert_eq!(parse_buckets(b).iter().map(|w| w.pct).collect::<Vec<_>>(), [100.0]);
    }

    #[test]
    fn a_sub_agent_without_a_folder_takes_its_parents_and_history_fills_the_rest() {
        let dir = crate::config::temp_path();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("history.jsonl"), "{\"conversationId\":\"c1\",\"workspace\":\"C:\\\\W\\\\Proj\"}\nnot json\n").unwrap();
        assert_eq!(workspace_map(&dir).get("c1").map(String::as_str), Some(r"C:\W\Proj"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
