//! `voice.log`, in the data folder: a line each time read-aloud and its
//! highlight lose step, so it is seen when it happens and not guessed later.

use std::{fs::OpenOptions, io::Write, path::PathBuf, sync::OnceLock};

/// Appends `what` with the time (UTC). Tests write nothing.
pub fn note(what: &str) {
    if cfg!(test) {
        return;
    }
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    let path = PATH.get_or_init(|| crate::data_dir::resolve().join("voice.log"));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {what}", stamp(crate::measure::now_ms() / 1000));
    }
}

/// `secs` since 1970 as `2026-12-18 14:03:27` (UTC).
fn stamp(secs: i64) -> String {
    let (days, s) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_time_is_written_as_its_utc_date() {
        assert_eq!(super::stamp(0), "1970-01-01 00:00:00");
        assert_eq!(super::stamp(1_797_602_607), "2026-12-18 14:03:27");
    }
}
