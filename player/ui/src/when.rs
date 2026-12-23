//! Local dates and times for History and Activity, without a date library: the zone
//! offset comes from the system (`localtime_r`), the calendar maths from Howard Hinnant's
//! `civil_from_days` / `days_from_civil`.

use std::time::{SystemTime, UNIX_EPOCH};

const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// Unix time now, in seconds.
pub(crate) fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Seconds east of UTC in the system's time zone at unix time `ts` (0 where there is no zone database).
pub(crate) fn utc_offset(ts: i64) -> i64 {
    #[cfg(unix)]
    {
        // SAFETY: localtime_r only writes into `tm`, which lives in this frame.
        unsafe {
            let t = ts as libc::time_t;
            let mut tm: libc::tm = std::mem::zeroed();
            if !libc::localtime_r(&t, &mut tm).is_null() {
                return tm.tm_gmtoff as i64;
            }
        }
    }
    #[cfg(windows)]
    {
        // Windows' `tm` has no UTC offset: read the local date and time and subtract the instant.
        // SAFETY: localtime_s only writes into `tm`, which lives in this frame.
        unsafe {
            let t = ts as libc::time_t;
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_s(&mut tm, &t) == 0 {
                let day = days_from_civil(tm.tm_year as i64 + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32);
                let local = day * 86_400 + tm.tm_hour as i64 * 3600 + tm.tm_min as i64 * 60 + tm.tm_sec as i64;
                return local - ts;
            }
        }
    }
    let _ = ts;
    0
}

/// Days since 1970-01-01 of unix time `ts` in a zone `off` seconds east of UTC.
pub(crate) fn local_day(ts: f64, off: i64) -> i64 {
    (ts as i64 + off).div_euclid(86_400)
}

/// (year, month 1–12, day 1–31) of a day number (days since 1970-01-01).
pub(crate) fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Day number (days since 1970-01-01) of a calendar date.
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let (m, d) = (i64::from(m), i64::from(d));
    let doy = (153 * if m > 2 { m - 3 } else { m + 9 } + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Unix seconds of a server time: "2026-11-30T21:10:00.000000+00:00", "2026-11-30 10:00:00" or "…Z"
/// (no zone means UTC).
pub(crate) fn parse_iso(s: &str) -> Option<f64> {
    let s = s.trim();
    let mut date = s.get(0..10)?.split('-');
    let y: i64 = date.next()?.parse().ok()?;
    let m: u32 = date.next()?.parse().ok()?;
    let d: u32 = date.next()?.parse().ok()?;
    let rest = s.get(11..).unwrap_or("");
    let field = |a: usize, b: usize| rest.get(a..b).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let (hh, mm, ss) = (field(0, 2), field(3, 5), field(6, 8));
    let off = match rest.rfind(['+', '-']).filter(|&i| i >= 8) {
        Some(i) => {
            let z = &rest[i..];
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let h: i64 = z.get(1..3)?.parse().ok()?;
            let mi: i64 = z.get(4..6).and_then(|v| v.parse().ok()).unwrap_or(0);
            sign * (h * 3600 + mi * 60)
        }
        None => 0,
    };
    Some((days_from_civil(y, m, d) * 86_400 + hh * 3600 + mm * 60 + ss - off) as f64)
}

/// How long ago, as the pages say it: "just now", "4 min ago", "2 hr ago", "3 days ago".
pub(crate) fn ago(secs: f64) -> String {
    let m = (secs.max(0.0) / 60.0).floor() as i64;
    match m {
        0 => "just now".to_owned(),
        1..=59 => format!("{m} min ago"),
        60..=2879 => format!("{} hr ago", m / 60),
        _ => format!("{} days ago", m / 1440),
    }
}

/// Local date and time "2026-11-30 21:10" of unix time `ts`.
pub(crate) fn date_time(ts: f64) -> String {
    let off = utc_offset(ts as i64);
    let (y, m, d) = civil(local_day(ts, off));
    format!("{y}-{m:02}-{d:02} {}", clock(ts, off))
}

/// History day label: "Today", "Yesterday", else "Monday, 1 December" (the year added when it differs).
pub(crate) fn day_label(day: i64, today: i64) -> String {
    match today - day {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        _ => {
            let (y, m, d) = civil(day);
            let weekday = WEEKDAYS[(day + 4).rem_euclid(7) as usize];
            let month = MONTHS[m as usize - 1];
            if y == civil(today).0 { format!("{weekday}, {d} {month}") } else { format!("{weekday}, {d} {month} {y}") }
        }
    }
}

/// "Dec 7, 2026" of unix time `ts`, by UTC: the day an episode is dated.
pub(crate) fn short_date(ts: f64) -> String {
    let (y, m, d) = civil(local_day(ts, 0));
    format!("{} {d}, {y}", &MONTHS[m as usize - 1][..3])
}

/// Local clock time "21:05" of unix time `ts` in a zone `off` seconds east of UTC.
pub(crate) fn clock(ts: f64, off: i64) -> String {
    let s = (ts as i64 + off).rem_euclid(86_400);
    format!("{:02}:{:02}", s / 3600, s % 3600 / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs on every CI system (macOS, Linux, Windows): the offset is a real time zone, and the local day it gives
    /// is the day the system's own clock reads.
    #[test]
    fn the_local_offset_is_a_real_time_zone() {
        let now = now_secs() as i64;
        let off = utc_offset(now);
        assert!(off.abs() <= 14 * 3600 && off % 900 == 0, "offset {off}");
        let (y, m, d) = civil(local_day(now as f64, off));
        assert!((2024..2200).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d));
    }

    #[test]
    fn calendar_days_and_labels() {
        assert_eq!(civil(0), (1970, 1, 1));
        // 2026-12-03 is day 20_790 and a Thursday.
        assert_eq!(civil(20_790), (2026, 12, 3));
        assert_eq!(civil(20_789 - 365), (2025, 12, 2));
        assert_eq!(day_label(20_790, 20_790), "Today");
        assert_eq!(day_label(20_789, 20_790), "Yesterday");
        assert_eq!(day_label(20_787, 20_790), "Monday, 30 November");
        assert_eq!(day_label(20_789 - 365, 20_790), "Tuesday, 2 December 2025");
        // 2026-12-03 00:41 UTC, shown in UTC and in UTC+1.
        let ts = 20_790.0 * 86_400.0 + 41.0 * 60.0;
        assert_eq!(clock(ts, 0), "00:41");
        assert_eq!(clock(ts, 3600), "01:41");
        assert_eq!(local_day(ts, -3600), 20_789);
        assert_eq!(short_date(ts), "Dec 3, 2026");
    }

    #[test]
    fn server_times_and_ago() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2026, 12, 3), 20_790);
        assert_eq!(days_from_civil(2024, 2, 29) + 1, days_from_civil(2024, 3, 1));
        let t = 20_787.0 * 86_400.0 + 21.0 * 3600.0 + 600.0;
        assert_eq!(parse_iso("2026-11-30T21:10:00.000000+00:00"), Some(t));
        assert_eq!(parse_iso("2026-11-30 21:10:00"), Some(t));
        assert_eq!(parse_iso("2026-11-30T22:10:00+01:00"), Some(t));
        assert_eq!(parse_iso("2026-11-30T21:10:00Z"), Some(t));
        assert_eq!(parse_iso("soon"), None);
        assert_eq!(ago(30.0), "just now");
        assert_eq!(ago(4.0 * 60.0 + 5.0), "4 min ago");
        assert_eq!(ago(3.0 * 3600.0), "3 hr ago");
        assert_eq!(ago(3.0 * 86_400.0), "3 days ago");
    }
}
