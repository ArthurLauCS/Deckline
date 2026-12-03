//! 额度、唤醒和 Token 用量在界面线程上的状态，和什么时候交给后台去查（结果经 `Msg::Meter` 送回）。
//! - 额度：本机当前 Claude 账号、其他本机 Claude 账号（见 `accounts`）、本机反重力账号（见 `agy`）各自按时查；没查成时继续显示上一次的数。
//!   登录过期时在后台静默刷新一次登录，30 分钟内不再试。
//! - 打卡：开着本机空闲自动打卡、又没配对 VPS 时，5 小时窗口没在跑的本机 Claude 账号各打一次卡；配对了 VPS 时由 VPS 接管。
//! - 唤醒：配对了 VPS 时每分钟查一次服务器的状态，每 5 分钟查一次各 Token 的账号和额度（见 `waker`）。
//! - 用量：一个常驻的扫描线程增量读对话记录（见 `tokens`），读到新的才送回来；界面每分钟叫它扫一次（窗口藏在托盘里、吸顶收起时不叫），
//!   切进「用量」页时马上叫一次。汇总变了每分钟最多存一次 history.txt。
//!
//! 测试里不开后台（见 `Meter::off`），只用界面这一半。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};

use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};

use crate::accounts;
use crate::agy;
use crate::clock;
use crate::config::tr;
use crate::quota::{self, Fetch, Kind};
use crate::sync::{self, Msg};
use crate::sys;
use crate::tokens::{self, Days};
use crate::waker::{self, Identity, Status};

/// 查额度的间隔（秒）：当前账号和反重力查成了、其他账号查成了、没查成、限流或接口变了
const POLL_OK: i64 = 120;
const POLL_OTHER: i64 = 300;
const POLL_ERR: i64 = 60;
const POLL_SLOW: i64 = 300;
/// 刷新登录之后、还过期时多久再试（秒）
const REFRESH_AGAIN: i64 = 1800;
/// 打卡成功后等多久额度接口才反映出来、失败后多久再试（秒）
const PING_SETTLE: i64 = 600;
const PING_AGAIN: i64 = 900;
/// 查 VPS 状态、VPS 上各 Token 账号的间隔（秒）
const WAKER_EVERY: i64 = 60;
const IDENTITY_EVERY: i64 = 300;
/// 额度用到这个百分比变红（琥珀色的线在设置里选）
const RED_AT: f64 = 95.0;

/// 额度提醒线：用到 80%（默认）或 90% 变琥珀色，或关掉
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Alert {
    #[default]
    At80,
    At90,
    Off,
}

impl Alert {
    /// 设置文件里的写法
    pub fn key(self) -> &'static str {
        match self {
            Alert::At80 => "80",
            Alert::At90 => "90",
            Alert::Off => "off",
        }
    }

    /// 设置文件里的写法认回来；认不出为空
    pub fn from_key(s: &str) -> Option<Alert> {
        [Alert::At80, Alert::At90, Alert::Off].into_iter().find(|a| a.key() == s)
    }

    /// 从 ClaudeTile 的提醒线（百分比，0 是关）换过来
    pub fn from_pct(pct: u32) -> Alert {
        match pct {
            0 => Alert::Off,
            p if p >= 90 => Alert::At90,
            _ => Alert::At80,
        }
    }

    /// 设置弹层里的写法
    pub fn label(self) -> &'static str {
        match self {
            Alert::At80 => "80%",
            Alert::At90 => "90%",
            Alert::Off => tr("关", "Off"),
        }
    }

    /// 点一下换到的下一档：80% → 90% → 关 → 80%
    pub fn next(self) -> Alert {
        match self {
            Alert::At80 => Alert::At90,
            Alert::At90 => Alert::Off,
            Alert::Off => Alert::At80,
        }
    }

    /// 用到 `pct` 时算哪一级：0 平常、1 到了提醒线（琥珀）、2 到了 95%（红，提醒线关着时也是）
    pub fn level(self, pct: f64) -> u8 {
        let line = match self {
            Alert::At80 => Some(80.0),
            Alert::At90 => Some(90.0),
            Alert::Off => None,
        };
        if pct >= RED_AT {
            2
        } else {
            u8::from(line.is_some_and(|l| pct >= l))
        }
    }
}

/// 后台查完送回界面的一项
#[derive(Debug)]
pub enum Got {
    /// 一个本机 Claude 账号的额度（账号目录；为空是当前账号）
    Claude(Option<PathBuf>, Fetch),
    /// 本机反重力账号
    Agy(agy::Account),
    /// 打完卡（账号目录同上），成没成功
    Pinged(Option<PathBuf>, bool),
    /// 刷新完登录（账号目录同上）
    Refreshed(Option<PathBuf>),
    AgyRefreshed,
    /// VPS 上唤醒的状态、各 Token 的账号，或连不上的原因
    Waker(Result<Status, String>),
    Identity(Result<Vec<Identity>, String>),
    /// 添加账号的登录窗口关了：登进去的账号目录
    Login(PathBuf),
    /// 扫描线程读到了新用量：它手上全部的汇总
    Days(Days),
}

/// 一个账号：目录（本机其他 Claude 账号才有）、邮箱、套餐、额度，和后台查询、刷新登录、打卡的进度
#[derive(Debug)]
pub struct Account {
    pub dir: Option<PathBuf>,
    pub email: String,
    pub plan: String,
    pub quota: Fetch,
    /// 最近一次没查成、还在显示上一次查到的
    pub stale: bool,
    next_poll: i64,
    fetching: bool,
    refreshing: bool,
    next_refresh: i64,
    pinging: bool,
    next_ping: i64,
}

impl Account {
    /// 还没查过的账号
    pub fn new(dir: Option<PathBuf>, email: String) -> Account {
        Account { dir, email, plan: String::new(), quota: Fetch::Err(String::new()), stale: false, next_poll: 0, fetching: false, refreshing: false, next_refresh: 0, pinging: false, next_ping: 0 }
    }

    /// 收下一次查询结果，排好下次什么时候查（查成了 `ok` 秒后）：没查成而手上有查到的数时继续显示旧的、标成过时。显示的变了返回真
    fn take(&mut self, r: Fetch, now: i64, ok: i64) -> bool {
        self.fetching = false;
        self.next_poll = now
            + match &r {
                Fetch::Ok(_) => ok,
                Fetch::Err(e) if e.contains("429") => POLL_SLOW,
                Fetch::Changed(_) => POLL_SLOW,
                _ => POLL_ERR,
            };
        let (stale, quota) = match (&r, &self.quota) {
            (Fetch::Err(_), Fetch::Ok(_)) => (true, self.quota.clone()),
            _ => (false, r),
        };
        let changed = stale != self.stale || quota != self.quota;
        (self.stale, self.quota) = (stale, quota);
        changed
    }
}

/// 额度、唤醒和用量的状态（见模块说明）
pub struct Meter {
    /// 开着后台（测试里关着：什么都不去查）
    on: bool,
    /// 数据目录（其他账号的目录、VPS 配对文件、history.txt 都在这里）；用户目录；Claude Code 用的 ~/.claude
    data: PathBuf,
    home: PathBuf,
    claude: PathBuf,
    tx: Sender<Msg>,
    hwnd: usize,
    /// 配对了 VPS（见 `waker::linked`，每分钟重看一次）
    linked: bool,
    /// 本机当前 Claude 账号；它 5 小时额度最近的走势（时刻、百分比），换了重置时刻就重新记；
    /// 切换账号时它正在查：那次查询拿的是切换之前的凭证，回来时丢掉、重查
    pub me: Account,
    samples: Vec<(i64, f64)>,
    samples_reset: Option<i64>,
    refetch_me: bool,
    /// 本机其他 Claude 账号，按邮箱排
    pub others: Vec<Account>,
    /// 本机反重力账号
    pub agy: Account,
    /// VPS 上唤醒的状态、各 Token 的账号（还没查过、没配对时为空），下次查的时刻，在查
    pub waker: Option<Result<Status, String>>,
    waker_next: i64,
    waker_fetching: bool,
    pub identity: Option<Result<Vec<Identity>, String>>,
    identity_next: i64,
    identity_fetching: bool,
    /// 「+ 添加账号」的登录窗口开着
    logging_in: bool,
    /// 最近一次本机打卡成功的时刻
    pub last_ping: Option<i64>,
    /// 每天的 Token 用量；变了还没存
    pub days: Days,
    dirty: bool,
    /// 叫扫描线程扫一次
    scan: Option<Sender<()>>,
}

/// 用户目录（%USERPROFILE%）
fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
}

impl Meter {
    /// 正式运行：读回数据目录 `data` 下的 history.txt，开扫描线程；结果经 `tx` 送回窗口 `hwnd`
    pub fn new(data: PathBuf, tx: Sender<Msg>, hwnd: usize) -> Meter {
        let home = home();
        let days = tokens::from_text(&std::fs::read_to_string(data.join("history.txt")).unwrap_or_default());
        let (scan_tx, scan_rx) = mpsc::channel::<()>();
        let mut scanner = tokens::Scanner::new(home.join(".claude").join("projects"), agy::dir(&home));
        let back = tx.clone();
        std::thread::spawn(move || {
            // 启动后头一次要把几 GB 的对话记录从头读一遍：CPU 和磁盘都让着界面和前台的程序
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
            }
            while scan_rx.recv().is_ok() {
                // 攒着的请求一次扫完
                while scan_rx.try_recv().is_ok() {}
                if scanner.scan() && !sync::deliver(&back, Msg::Meter(Got::Days(scanner.days.clone())), hwnd) {
                    return;
                }
            }
        });
        Meter { scan: Some(scan_tx), on: true, ..Meter::off(data, tx, hwnd, days, home) }
    }

    /// 不开后台的：测试里用，`new` 也从它起步
    pub fn off(data: PathBuf, tx: Sender<Msg>, hwnd: usize, days: Days, home: PathBuf) -> Meter {
        let claude = home.join(".claude");
        Meter {
            on: false,
            linked: waker::linked(&data),
            data,
            claude,
            home,
            tx,
            hwnd,
            me: Account::new(None, String::new()),
            samples: Vec::new(),
            samples_reset: None,
            refetch_me: false,
            others: Vec::new(),
            agy: Account::new(None, String::new()),
            waker: None,
            waker_next: 0,
            waker_fetching: false,
            identity: None,
            identity_next: 0,
            identity_fetching: false,
            logging_in: false,
            last_ping: None,
            days,
            dirty: false,
            scan: None,
        }
    }

    /// 配对了 VPS（见 `waker::linked`）
    pub fn linked(&self) -> bool {
        self.linked
    }

    /// 在后台线程里跑 `f`，结果送回界面线程；后台关着时不跑
    fn bg(&self, f: impl FnOnce() -> Got + Send + 'static) {
        if !self.on {
            return;
        }
        let (tx, hwnd) = (self.tx.clone(), self.hwnd);
        std::thread::spawn(move || sync::deliver(&tx, Msg::Meter(f()), hwnd));
    }

    /// 叫扫描线程扫一次对话记录
    pub fn scan(&self) {
        if let Some(tx) = &self.scan {
            let _ = tx.send(());
        }
    }

    /// 每分钟一次：到点的额度、VPS 状态和账号查一下，过期的刷新登录，空闲的打卡（`ping` 是设置里的本机自动打卡），汇总变了存盘
    pub fn tick(&mut self, ping: bool) {
        let now = clock::now();
        self.linked = waker::linked(&self.data);
        if now >= self.me.next_poll {
            self.fetch(None);
        }
        let due: Vec<PathBuf> = self.others.iter().filter(|a| now >= a.next_poll).filter_map(|a| a.dir.clone()).collect();
        for dir in due {
            self.fetch(Some(dir));
        }
        if now >= self.agy.next_poll {
            self.fetch_agy();
        }
        if now >= self.waker_next {
            self.fetch_waker();
        }
        if now >= self.identity_next {
            self.fetch_identity();
        }
        self.tend(ping);
        if std::mem::take(&mut self.dirty) && self.on {
            let _ = sys::save_file(&self.data.join("history.txt"), &tokens::to_text(&self.days));
        }
    }

    /// 「刷新」：额度、VPS 状态和账号马上都查一次，对话记录马上扫一次
    pub fn refresh(&mut self) {
        let dirs: Vec<Option<PathBuf>> = std::iter::once(None).chain(self.others.iter().map(|a| a.dir.clone())).collect();
        for dir in dirs {
            self.fetch(dir);
        }
        self.fetch_agy();
        self.fetch_waker();
        self.fetch_identity();
        self.scan();
    }

    /// 账号目录 `dir`（为空是当前账号）对应的账号
    fn account(&mut self, dir: &Option<PathBuf>) -> Option<&mut Account> {
        match dir {
            None => Some(&mut self.me),
            Some(d) => self.others.iter_mut().find(|a| a.dir.as_ref() == Some(d)),
        }
    }

    /// 查一个本机 Claude 账号的额度（`dir` 为空是当前账号）；已经在查的不再查
    fn fetch(&mut self, dir: Option<PathBuf>) {
        let path = dir.clone().unwrap_or_else(|| self.claude.clone());
        let proxy = quota::proxy(&self.claude);
        let Some(a) = self.account(&dir) else { return };
        if std::mem::replace(&mut a.fetching, true) {
            return;
        }
        self.bg(move || Got::Claude(dir, quota::fetch(&path, proxy.as_deref())));
    }

    /// 查本机反重力账号；已经在查的不再查
    fn fetch_agy(&mut self) {
        if std::mem::replace(&mut self.agy.fetching, true) {
            return;
        }
        let proxy = quota::proxy(&self.claude);
        self.bg(move || Got::Agy(agy::fetch(proxy.as_deref())));
    }

    /// 查 VPS 上唤醒的状态；没配对时只排下次，已经在查的不再查
    fn fetch_waker(&mut self) {
        self.waker_next = clock::now() + WAKER_EVERY;
        if !self.linked() {
            self.waker = None;
            return;
        }
        if !std::mem::replace(&mut self.waker_fetching, true) {
            let data = self.data.clone();
            self.bg(move || Got::Waker(waker::fetch(&data)));
        }
    }

    /// 查 VPS 上各 Token 的账号和额度；没配对时只排下次，已经在查的不再查
    fn fetch_identity(&mut self) {
        self.identity_next = clock::now() + IDENTITY_EVERY;
        if !self.linked() {
            self.identity = None;
            return;
        }
        if !std::mem::replace(&mut self.identity_fetching, true) {
            let data = self.data.clone();
            self.bg(move || Got::Identity(waker::identity(&data)));
        }
    }

    /// 后台跑 claude 用的程序和代理
    fn claude_cmd(&self) -> (PathBuf, Option<String>) {
        (accounts::claude_exe(&self.home), quota::proxy(&self.claude))
    }

    /// 过期的账号各刷新一次登录（打着卡的等它跑完），还过期就 30 分钟后再试；开着本机自动打卡、又没配对 VPS 时，
    /// 5 小时窗口没在跑的账号各打一次卡（正在刷新登录的等它跑完）。额度查不到新的、还显示着旧数的不打：
    /// 旧数里的重置时刻早过了，会被当成一直空闲，额度接口限流期间就会每隔一阵打一次
    fn tend(&mut self, ping: bool) {
        let now = clock::now();
        let ping = ping && !self.linked();
        let (exe, proxy) = self.claude_cmd();
        let mut jobs: Vec<(Option<PathBuf>, bool)> = Vec::new();
        for a in std::iter::once(&mut self.me).chain(self.others.iter_mut()) {
            if a.pinging || a.refreshing {
                continue;
            }
            if now >= a.next_refresh && matches!(a.quota, Fetch::Expired) {
                (a.refreshing, a.next_refresh) = (true, now + REFRESH_AGAIN);
                jobs.push((a.dir.clone(), false));
            } else if ping && now >= a.next_ping && !a.stale && accounts::idle(&a.quota, now) {
                a.pinging = true;
                jobs.push((a.dir.clone(), true));
            }
        }
        for (dir, is_ping) in jobs {
            let (exe, proxy) = (exe.clone(), proxy.clone());
            if is_ping {
                self.bg(move || Got::Pinged(dir.clone(), accounts::ping(&exe, dir.as_deref(), proxy.as_deref())));
            } else {
                self.bg(move || {
                    accounts::refresh(&exe, dir.as_deref(), proxy.as_deref());
                    Got::Refreshed(dir)
                });
            }
        }
        if matches!(self.agy.quota, Fetch::Expired) && !self.agy.refreshing && now >= self.agy.next_refresh {
            (self.agy.refreshing, self.agy.next_refresh) = (true, now + REFRESH_AGAIN);
            let proxy = quota::proxy(&self.claude);
            self.bg(move || {
                agy::refresh(proxy.as_deref());
                Got::AgyRefreshed
            });
        }
    }

    /// 重读当前账号的邮箱、套餐和其他账号的列表：已有账号的额度留着，新出现的马上查（在 Claude Code 里 /login 换了账号也跟上）
    fn reload(&mut self) {
        let global = accounts::global_json(&self.claude, &self.home);
        self.me.email = accounts::email(&global).unwrap_or_default();
        self.me.plan = quota::creds(&self.claude).map(|c| c.plan).unwrap_or_default();
        let mut old = std::mem::take(&mut self.others);
        for (dir, email) in accounts::load(&self.data.join("accounts")) {
            if email == self.me.email {
                continue;
            }
            let plan = quota::creds(&dir).map(|c| c.plan).unwrap_or_default();
            let a = match old.iter().position(|a| a.dir.as_ref() == Some(&dir)) {
                Some(i) => Account { email, plan, ..old.swap_remove(i) },
                None => Account { plan, ..Account::new(Some(dir), email) },
            };
            self.others.push(a);
        }
        let fresh: Vec<PathBuf> = self.others.iter().filter(|a| a.next_poll == 0).filter_map(|a| a.dir.clone()).collect();
        for dir in fresh {
            self.fetch(Some(dir));
        }
    }

    /// 收下后台的一项结果（`ping` 是设置里的本机自动打卡）；显示的东西变了返回真
    pub fn got(&mut self, g: Got, ping: bool) -> bool {
        let now = clock::now();
        let changed = match g {
            Got::Claude(None, _) if std::mem::take(&mut self.refetch_me) => {
                self.me.fetching = false;
                self.fetch(None);
                false
            }
            Got::Claude(None, r) => {
                let changed = self.me.take(r, now, POLL_OK);
                if let Some(w) = self.me.quota.window(&Kind::Session).filter(|_| !self.me.stale) {
                    if self.samples_reset != w.resets {
                        self.samples.clear();
                        self.samples_reset = w.resets;
                    }
                    self.samples.push((now, w.pct));
                    self.samples.retain(|(t, _)| now - t <= 7200);
                }
                let before = (self.me.email.clone(), self.others.len());
                self.reload();
                changed || before != (self.me.email.clone(), self.others.len())
            }
            Got::Claude(dir, r) => self.account(&dir).is_some_and(|a| a.take(r, now, POLL_OTHER)),
            Got::Agy(acct) => {
                let changed = self.agy.take(acct.quota, now, POLL_OK) || acct.email != self.agy.email || acct.plan != self.agy.plan;
                (self.agy.email, self.agy.plan) = (acct.email, acct.plan);
                changed
            }
            Got::Pinged(dir, ok) => {
                if ok {
                    self.last_ping = Some(now);
                }
                if let Some(a) = self.account(&dir) {
                    (a.pinging, a.next_ping) = (false, now + if ok { PING_SETTLE } else { PING_AGAIN });
                }
                self.fetch(dir);
                ok
            }
            Got::Refreshed(dir) => {
                if let Some(a) = self.account(&dir) {
                    a.refreshing = false;
                }
                self.fetch(dir);
                false
            }
            Got::AgyRefreshed => {
                self.agy.refreshing = false;
                self.fetch_agy();
                false
            }
            Got::Waker(r) => {
                self.waker_fetching = false;
                let changed = self.waker.as_ref() != Some(&r);
                self.waker = Some(r);
                changed
            }
            Got::Identity(r) => {
                self.identity_fetching = false;
                let changed = self.identity.as_ref() != Some(&r);
                self.identity = Some(r);
                changed
            }
            Got::Login(dir) => {
                self.logging_in = false;
                // 没登录成功、或登的是当前账号就删掉这个目录；登的是列表里已有的账号就换掉旧目录。
                // 登录窗口开着时额度回来过，列表重读时已经把这个新目录当成一个账号收进来了：它不算旧目录
                match accounts::signed_in(&dir) {
                    Some(e) if e != self.me.email => {
                        for old in self.others.iter().filter(|a| a.email == e).filter_map(|a| a.dir.as_deref()).filter(|d| *d != dir) {
                            let _ = std::fs::remove_dir_all(old);
                        }
                    }
                    _ => {
                        let _ = std::fs::remove_dir_all(&dir);
                    }
                }
                self.reload();
                true
            }
            Got::Days(days) => {
                tokens::merge_max(&mut self.days, &days);
                self.dirty = true;
                true
            }
        };
        self.tend(ping);
        changed
    }

    /// 切到本机其他账号 `dir`：打卡、刷新登录的 claude 进程可能正在改凭证，这时不切。两个账号的额度先对调着显示，再各查一次。
    /// 切不成时返回给用户看的原因
    pub fn switch(&mut self, dir: &Path) -> Result<(), String> {
        let busy = std::iter::once(&self.me).chain(&self.others).any(|a| a.pinging || a.refreshing);
        let global = accounts::global_json(&self.claude, &self.home);
        let Some(i) = self.others.iter().position(|a| a.dir.as_deref() == Some(dir)) else { return Ok(()) };
        if busy {
            return Err(tr("有账号正在打卡或刷新登录，稍后再切", "An account is busy pinging or signing in; try again shortly").into());
        }
        accounts::switch(&self.claude, &global, &self.data.join("accounts"), dir)?;
        // 额度连同过时标记、下次打卡和刷新登录的时刻跟着账号走
        let (old_email, old_stale) = (std::mem::take(&mut self.me.email), self.me.stale);
        let b = &mut self.others[i];
        let old = std::mem::replace(&mut self.me.quota, std::mem::replace(&mut b.quota, Fetch::Err(String::new())));
        (self.me.stale, self.me.next_ping, self.me.next_refresh, self.samples_reset) = (b.stale, b.next_ping, b.next_refresh, None);
        self.samples.clear();
        self.reload();
        if let Some(a) = self.others.iter_mut().find(|a| a.email == old_email) {
            (a.quota, a.stale) = (old, old_stale);
        }
        self.refetch_me = self.me.fetching;
        self.fetch(None);
        Ok(())
    }

    /// 「+ 添加账号」：开一个控制台窗口在新的账号目录里登录，窗口关了再看登进去的是谁；登录窗口还开着时不再开
    pub fn add_account(&mut self) {
        if std::mem::replace(&mut self.logging_in, true) {
            return;
        }
        let (exe, proxy) = self.claude_cmd();
        let dir = self.data.join("accounts").join(format!("new-{}", clock::now()));
        self.bg(move || {
            accounts::login(&exe, &dir, proxy.as_deref());
            Got::Login(dir)
        });
    }

    /// 「SSH 配置」：开 VPS 上的配置终端
    pub fn configure(&self) -> Result<(), String> {
        waker::configure(&self.data)
    }

    /// 按当前账号最近的走势，5 小时额度什么时候用完（Unix 秒）；不在重置之前用完、估不出时为空
    pub fn eta(&self) -> Option<i64> {
        let resets = self.me.quota.window(&Kind::Session)?.resets;
        quota::eta(&self.samples, clock::now()).filter(|t| resets.is_none_or(|r| *t < r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::Window;

    fn meter() -> Meter {
        let (tx, _rx) = mpsc::channel();
        let dir = crate::config::temp_path();
        Meter::off(dir.clone(), tx, 0, Days::new(), dir)
    }

    #[test]
    fn the_alert_line_turns_amber_at_its_setting_and_red_at_95_even_when_off() {
        assert_eq!([79.9, 80.0, 94.0, 95.0].map(|p| Alert::At80.level(p)), [0, 1, 1, 2]);
        assert_eq!([85.0, 90.0].map(|p| Alert::At90.level(p)), [0, 1]);
        assert_eq!([94.0, 99.0].map(|p| Alert::Off.level(p)), [0, 2]);
        assert_eq!([0, 80, 90, 95].map(Alert::from_pct), [Alert::Off, Alert::At80, Alert::At90, Alert::At90]);
        assert_eq!(Alert::Off.next(), Alert::At80);
    }

    #[test]
    fn a_failed_poll_keeps_the_last_numbers_marked_stale_and_waits_longer_when_rate_limited() {
        let mut m = meter();
        let ok = Fetch::Ok(vec![Window { kind: Kind::Session, pct: 30.0, resets: Some(clock::now() + 3600) }]);
        assert!(m.got(Got::Claude(None, ok.clone()), false));
        assert_eq!((m.me.quota.clone(), m.me.stale), (ok.clone(), false));
        // 同样的数再来一次：显示的没变
        assert!(!m.got(Got::Claude(None, ok.clone()), false));
        assert!(m.got(Got::Claude(None, Fetch::Err("HTTP 429".into())), false));
        assert_eq!((m.me.quota.clone(), m.me.stale), (ok, true));
        assert!(m.me.next_poll - clock::now() >= POLL_SLOW - 1);
        // 过期替换掉旧的数
        assert!(m.got(Got::Claude(None, Fetch::Expired), false));
        assert_eq!(m.me.quota, Fetch::Expired);
    }

    #[test]
    fn an_expired_login_is_refreshed_once_and_pings_wait_for_the_setting_and_an_unpaired_vps() {
        let mut m = meter();
        m.got(Got::Claude(None, Fetch::Expired), false);
        assert!(m.me.refreshing && !m.me.pinging);
        // 刷新完、还是过期：30 分钟内不再刷新；没开自动打卡不打
        m.got(Got::Refreshed(None), false);
        m.got(Got::Claude(None, Fetch::Expired), false);
        assert!(!m.me.refreshing && !m.me.pinging);
        // 开着自动打卡：窗口没在跑就打
        m.got(Got::Claude(None, Fetch::Ok(vec![Window { kind: Kind::Session, pct: 0.0, resets: None }])), true);
        assert!(m.me.pinging);
        m.got(Got::Pinged(None, true), true);
        assert!(!m.me.pinging && m.last_ping.is_some() && m.me.next_ping > clock::now());
        // 配对了 VPS：不打
        let mut linked = meter();
        std::fs::create_dir_all(&linked.data).unwrap();
        std::fs::write(linked.data.join(waker::CONFIG), "{}").unwrap();
        // 每分钟重看一次配对
        linked.tick(true);
        linked.got(Got::Claude(None, Fetch::Ok(vec![])), true);
        assert!(!linked.me.pinging);
        let _ = std::fs::remove_dir_all(&linked.data);
    }

    #[test]
    fn a_stale_quota_whose_window_already_reset_does_not_trigger_a_ping() {
        let mut m = meter();
        let past = Fetch::Ok(vec![Window { kind: Kind::Session, pct: 40.0, resets: Some(clock::now() - 60) }]);
        m.got(Got::Claude(None, past), false);
        // 接口限流：还显示旧数（标成过时），不拿它打卡
        m.got(Got::Claude(None, Fetch::Err("HTTP 429".into())), true);
        assert!(m.me.stale && !m.me.pinging);
    }

    #[test]
    fn a_quota_asked_for_before_a_switch_is_dropped_and_asked_again() {
        let mut m = meter();
        (m.refetch_me, m.me.fetching) = (true, true);
        let ok = Fetch::Ok(vec![Window { kind: Kind::Session, pct: 70.0, resets: None }]);
        assert!(!m.got(Got::Claude(None, ok.clone()), false));
        assert_eq!(m.me.quota, Fetch::Err(String::new()));
        // 重查的那次回来照常收下
        m.me.fetching = false;
        assert!(m.got(Got::Claude(None, ok.clone()), false));
        assert_eq!(m.me.quota, ok);
    }

    #[test]
    fn a_new_login_replaces_the_old_folder_of_the_same_account_even_after_the_list_picked_it_up() {
        let mut m = meter();
        let account = |name: &str| {
            let d = m.data.join("accounts").join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(quota::CREDS), "{}").unwrap();
            std::fs::write(d.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"b@x"}}"#).unwrap();
            d
        };
        let (old, new) = (account("b"), account("new-1"));
        // 登录窗口开着时额度回来、重读了列表：新目录已经在列表里
        m.reload();
        assert_eq!(m.others.len(), 2);
        m.got(Got::Login(new.clone()), false);
        assert!(new.is_dir() && !old.exists());
        assert_eq!(m.others.iter().filter_map(|a| a.dir.clone()).collect::<Vec<_>>(), [new]);
        let _ = std::fs::remove_dir_all(&m.data);
    }

    #[test]
    fn switching_carries_each_account_s_stale_mark_and_only_one_login_window_opens_at_a_time() {
        let mut m = meter();
        // 默认目录登着 a，accounts 里还有 b
        std::fs::create_dir_all(&m.claude).unwrap();
        std::fs::write(m.claude.join(quota::CREDS), "A").unwrap();
        std::fs::write(accounts::global_json(&m.claude, &m.home), r#"{"oauthAccount":{"emailAddress":"a@x"}}"#).unwrap();
        let b = m.data.join("accounts").join("b");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join(quota::CREDS), "B").unwrap();
        std::fs::write(b.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"b@x"}}"#).unwrap();
        m.reload();
        assert_eq!((m.me.email.as_str(), m.others.len()), ("a@x", 1));
        let q = |p: f64| Fetch::Ok(vec![Window { kind: Kind::Session, pct: p, resets: None }]);
        (m.me.quota, m.others[0].quota, m.others[0].stale) = (q(10.0), q(20.0), true);
        m.switch(&b).unwrap();
        assert_eq!((m.me.email.as_str(), m.me.quota.clone(), m.me.stale), ("b@x", q(20.0), true));
        let a = m.others.iter().find(|a| a.email == "a@x").unwrap();
        assert_eq!((a.quota.clone(), a.stale), (q(10.0), false));
        // 登录窗口开着时再点「+ 添加账号」不再开；窗口关了才能再开
        m.add_account();
        assert!(m.logging_in);
        m.got(Got::Login(m.data.join("accounts").join("new-x")), false);
        assert!(!m.logging_in);
        let _ = std::fs::remove_dir_all(&m.data);
    }

    #[test]
    fn new_usage_merges_by_taking_the_larger_value_and_is_saved_on_the_next_tick() {
        let mut m = meter();
        let day = |n: u64| Days::from([(20000, [(("p".to_string(), "claude-x".to_string()), [n, 0, 0, 0])].into())]);
        m.days = day(50);
        assert!(m.got(Got::Days(day(30)), false));
        assert_eq!(tokens::split(&m.days, 20000, 20000, false), (50, 0));
        assert!(m.dirty);
    }
}
