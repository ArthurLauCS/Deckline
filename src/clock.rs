//! 额度、用量和唤醒用到的时间换算：ISO 8601 → Unix 秒，Unix 秒 → 天号（1970-01-01 起的天数）和时分，按设置里选的时区显示时刻。
//! 本机时区按系统设置，夏令时按各自日期换算（见 `sys::local_time`）；北京时间固定是 UTC+8。

use crate::config::tr;
use crate::sys;

/// 显示时刻用的时区：本机（默认）、北京、UTC
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tz {
    #[default]
    Local,
    Beijing,
    Utc,
}

impl Tz {
    /// 设置文件里的写法
    pub fn key(self) -> &'static str {
        match self {
            Tz::Local => "local",
            Tz::Beijing => "beijing",
            Tz::Utc => "utc",
        }
    }

    /// 设置文件里的写法认回来；认不出为空
    pub fn from_key(s: &str) -> Option<Tz> {
        [Tz::Local, Tz::Beijing, Tz::Utc].into_iter().find(|t| t.key() == s)
    }

    /// 设置弹层里的名字
    pub fn label(self) -> &'static str {
        match self {
            Tz::Local => tr("本机时间", "Local"),
            Tz::Beijing => tr("北京时间", "Beijing"),
            Tz::Utc => "UTC",
        }
    }

    /// 点一下换到的下一个：本机 → 北京 → UTC → 本机
    pub fn next(self) -> Tz {
        match self {
            Tz::Local => Tz::Beijing,
            Tz::Beijing => Tz::Utc,
            Tz::Utc => Tz::Local,
        }
    }
}

/// 现在的 Unix 秒
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// 公历日期 → 天号（Howard Hinnant 的 days_from_civil）
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i32 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy as i32;
    era * 146097 + doe - 719468
}

/// 天号 → 年、月、日
pub fn civil(day: i32) -> (i32, u32, u32) {
    let z = day + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + (m <= 2) as i32, m, d)
}

/// 天号是星期几：0 是周一，6 是周日
pub fn weekday(day: i32) -> u32 {
    (day + 3).rem_euclid(7) as u32
}

/// "2026-10-17T17:08:14.600Z"、"2026-10-17 17:08:14+00:00" 这样的时刻 → Unix 秒；认不出为空
pub fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let n = |at: usize, len: usize| -> Option<i64> { s.get(at..at + len)?.parse().ok() };
    if b.len() < 19 || b[4] != b'-' || (b[10] != b'T' && b[10] != b' ') {
        return None;
    }
    let day = days_from_civil(n(0, 4)? as i32, n(5, 2)? as u32, n(8, 2)? as u32) as i64;
    let mut t = day * 86400 + n(11, 2)? * 3600 + n(14, 2)? * 60 + n(17, 2)?;
    // 跳过小数秒，再看时区
    let mut i = 19;
    while i < b.len() && (b[i] == b'.' || b[i].is_ascii_digit()) {
        i += 1;
    }
    if let Some(&sign) = b.get(i).filter(|c| **c == b'+' || **c == b'-') {
        let off = n(i + 1, 2)? * 3600 + n(i + 4, 2)? * 60;
        t -= if sign == b'+' { off } else { -off };
    }
    Some(t)
}

/// Unix 秒在时区 `tz` 里的天号、时、分
fn at(t: i64, tz: Tz) -> (i32, u32, u32) {
    let fixed = |off: i64| {
        let s = t + off;
        (s.div_euclid(86400) as i32, (s.rem_euclid(86400) / 3600) as u32, (s.rem_euclid(3600) / 60) as u32)
    };
    match tz {
        Tz::Local => match sys::local_time(t * 1000) {
            [0, ..] => fixed(0),
            [y, mo, d, h, mi, _] => (days_from_civil(y as i32, mo as u32, d as u32), h as u32, mi as u32),
        },
        Tz::Beijing => fixed(8 * 3600),
        Tz::Utc => fixed(0),
    }
}

/// Unix 秒在本机时区的天号（Token 用量按本机日期记）
pub fn local_day(t: i64) -> i32 {
    at(t, Tz::Local).0
}

/// 本机的今天
pub fn today() -> i32 {
    local_day(now())
}

/// Unix 秒 `t` 在时区 `tz` 里的「HH:MM」；和现在不是同一天时是「MM-DD HH:MM」
pub fn moment(t: i64, tz: Tz) -> String {
    let (day, h, m) = at(t, tz);
    if day == at(now(), tz).0 {
        format!("{h:02}:{m:02}")
    } else {
        let (_, mo, d) = civil(day);
        format!("{mo:02}-{d:02} {h:02}:{m:02}")
    }
}

/// 第 `m` 月（1 起）的简写：「12月」「Dec」
pub fn month_word(m: u32) -> String {
    const EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if crate::config::is_en() { EN[m as usize - 1].to_string() } else { format!("{m}月") }
}

/// 天号写成「12月1日」「Dec 1」
pub fn date(day: i32) -> String {
    let (_, m, d) = civil(day);
    if crate::config::is_en() { format!("{} {d}", month_word(m)) } else { format!("{m}月{d}日") }
}

/// 天号是星期几的写法：「周一」…「周日」「Mon」…「Sun」
pub fn weekday_word(day: i32) -> &'static str {
    const ZH: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
    const EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let i = weekday(day) as usize;
    if crate::config::is_en() { EN[i] } else { ZH[i] }
}

/// 秒数写成「2h 15m」「24m」，不足一分钟按一分钟
pub fn span(secs: i64) -> String {
    let m = (secs.max(60) + 59) / 60;
    if m >= 60 { format!("{}h {}m", m / 60, m % 60) } else { format!("{m}m") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_days_round_trip_and_2026_10_18_is_a_sunday() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2026, 10, 18), 20744);
        for d in [-1000, 0, 59, 20744, 30000] {
            let (y, m, dd) = civil(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
        assert_eq!(weekday(20744), 6);
        assert_eq!(weekday(20745), 0);
    }

    #[test]
    fn iso_times_with_fractions_and_offsets_read_as_the_same_moment() {
        let z = parse_iso("2026-10-17T17:08:14.600Z").unwrap();
        assert_eq!(z, 20743 * 86400 + 17 * 3600 + 8 * 60 + 14);
        assert_eq!(parse_iso("2026-10-17T17:08:14.600000+00:00"), Some(z));
        assert_eq!(parse_iso("2026-10-17 17:08:14.600000+00:00"), Some(z));
        assert_eq!(parse_iso("2026-10-17T19:08:14+02:00"), Some(z));
        assert_eq!(parse_iso("bad"), None);
    }

    #[test]
    fn beijing_and_utc_shift_by_their_fixed_offsets_and_local_follows_the_system() {
        let t = parse_iso("2026-10-20T23:00:00Z").unwrap();
        assert_eq!(at(t, Tz::Beijing), (days_from_civil(2026, 10, 21), 7, 0));
        assert_eq!(at(t, Tz::Utc), (days_from_civil(2026, 10, 20), 23, 0));
        let [y, mo, d, h, mi, _] = sys::local_time(t * 1000);
        assert_eq!(at(t, Tz::Local), (days_from_civil(y as i32, mo as u32, d as u32), h as u32, mi as u32));
        // 不是今天的时刻带上日期
        assert_eq!(moment(t, Tz::Utc), "10-20 23:00");
        assert_eq!(moment(now(), Tz::Utc).len(), 5);
    }

    #[test]
    fn spans_round_up_to_whole_minutes() {
        assert_eq!(span(30), "1m");
        assert_eq!(span(24 * 60), "24m");
        assert_eq!(span(2 * 3600 + 15 * 60), "2h 15m");
        assert_eq!(date(days_from_civil(2026, 12, 1)), "12月1日");
        assert_eq!(weekday_word(days_from_civil(2026, 12, 1)), "周二");
        assert_eq!(Tz::from_key("beijing"), Some(Tz::Beijing));
        assert_eq!(Tz::Utc.next(), Tz::Local);
    }
}
