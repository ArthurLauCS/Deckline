//! 额度和用量用到的时间换算：ISO 8601 与 Unix 秒、公历日期天号及本机时区时刻的互转。

use crate::fault::local_time;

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

/// Unix 秒在本机时区里的天号、时、分
fn at(t: i64) -> (i32, u32, u32) {
    match local_time(t.max(0) as u64) {
        None => (t.div_euclid(86400) as i32, (t.rem_euclid(86400) / 3600) as u32, (t.rem_euclid(3600) / 60) as u32),
        Some(l) => (days_from_civil(l.wYear as i32, l.wMonth as u32, l.wDay as u32), l.wHour as u32, l.wMinute as u32),
    }
}

/// Unix 秒在本机时区的天号（Token 用量按本机日期记）
pub fn local_day(t: i64) -> i32 {
    at(t).0
}

/// 本机的今天
pub fn today() -> i32 {
    local_day(now())
}

/// Unix 秒 `t` 的本机「HH:MM」；和现在不是同一天时是「MM-DD HH:MM」
pub fn moment(t: i64) -> String {
    let (day, h, m) = at(t);
    if day == at(now()).0 {
        format!("{h:02}:{m:02}")
    } else {
        let (_, mo, d) = civil(day);
        format!("{mo:02}-{d:02} {h:02}:{m:02}")
    }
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
    fn local_time_follows_the_system_and_moment_includes_date_for_other_days() {
        let t = parse_iso("2026-10-20T23:00:00Z").unwrap();
        let l = local_time(t as u64).unwrap();
        let (mo, d, h, mi) = (l.wMonth, l.wDay, l.wHour, l.wMinute);
        assert_eq!(at(t), (days_from_civil(l.wYear as i32, mo as u32, d as u32), h as u32, mi as u32));
        // 不是今天的时刻带上日期
        assert_eq!(moment(t), format!("{mo:02}-{d:02} {h:02}:{mi:02}"));
        assert_eq!(moment(now()).len(), 5);
    }
}
