//! Consistent numbers across the app and the CLI.

/// `0 B`, `812 KB`, `1.4 GB`. Decimal digits only below 10; 1024-based, with
/// the unit names Windows uses.
pub fn bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    // 1023.5 would round to "1024"; move up a unit instead.
    while value >= 1023.5 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value < 9.95 { format!("{value:.1} {}", UNITS[unit]) } else { format!("{value:.0} {}", UNITS[unit]) }
}

pub fn speed(bytes_per_second: u64) -> String {
    format!("{}/s", bytes(bytes_per_second))
}

/// How much of it is done: `0.6 of 1.4 GB`, `600 MB of 1.4 GB`.
pub fn amount(done: u64, total: u64) -> String {
    let (done, total) = (bytes(done.min(total)), bytes(total));
    match (done.rsplit_once(' '), total.rsplit_once(' ')) {
        (Some((number, unit)), Some((_, other))) if unit == other => format!("{number} of {total}"),
        _ => format!("{done} of {total}"),
    }
}

/// `less than a minute`, `4 min`, `2 h 10 min`.
pub fn duration(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    match (minutes / 60, minutes % 60) {
        (0, 0 | 1) => "less than a minute".into(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// `1,204`
pub fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `1 file`, `12 files`
pub fn plural(value: u64, one: &str, many: &str) -> String {
    format!("{} {}", count(value), if value == 1 { one } else { many })
}

/// Share saved compared with downloading everything, in whole percent, rounded
/// down so that it never overstates. `None` when nothing was saved.
pub fn saved_percent(downloaded: u64, full: u64) -> Option<u8> {
    let saved = full.checked_sub(downloaded).filter(|s| *s > 0 && full > 0)?;
    let percent = (u128::from(saved) * 100 / u128::from(full)) as u8;
    (percent > 0).then_some(percent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1536), "1.5 KB");
        assert_eq!(bytes(1024 * 1024 - 1), "1.0 MB");
        assert_eq!(bytes(107_374_182_400), "100 GB");
        assert_eq!(amount(600 << 20, 1_400 << 20), "600 MB of 1.4 GB");
        assert_eq!(amount(1_100 << 20, 1_400 << 20), "1.1 of 1.4 GB");
        assert_eq!(duration(0), "less than a minute");
        assert_eq!(duration(61), "2 min");
        assert_eq!(duration(7800), "2 h 10 min");
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!(count(999), "999");
        assert_eq!(plural(1, "file", "files"), "1 file");
        assert_eq!(saved_percent(10, 1000), Some(99));
        assert_eq!(saved_percent(1, 1_000_000), Some(99));
        assert_eq!(saved_percent(1000, 1000), None);
        assert_eq!(saved_percent(2000, 1000), None);
    }
}
