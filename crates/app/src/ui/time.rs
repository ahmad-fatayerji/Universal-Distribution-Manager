//! Days and times of day in lists are those of this PC. The dates of versions
//! are plain calendar dates that somebody stated, and are not touched.

use udm_api::{CalendarDate, DateLabel, UnixTime};
pub use udm_platform::local_offset_seconds;

/// The day at `at` where the clock is `offset` seconds ahead of UTC at that
/// moment. Screens pass [`local_offset_seconds`]; tests pass their own.
fn day_at(at: UnixTime, offset: impl Fn(UnixTime) -> i32) -> CalendarDate {
    let local = at.saturating_add(offset(at).into());
    CalendarDate::from_unix(local).unwrap_or_else(|| CalendarDate::new(1970, 1, 1).expect("a valid date"))
}

/// The day at `at` on this PC.
pub fn local_day(at: UnixTime) -> CalendarDate {
    day_at(at, local_offset_seconds)
}

/// `14:05`
pub fn time_at(at: UnixTime, offset: impl Fn(UnixTime) -> i32) -> String {
    let seconds = at.saturating_add(offset(at).into()).rem_euclid(86_400);
    format!("{:02}:{:02}", seconds / 3600, seconds / 60 % 60)
}

/// "Released December 28, 2026": a version's date and what it is, as every list
/// and dialog says it. Never the date alone.
pub fn date_words(date: &DateLabel) -> String {
    date.to_string().replacen(':', "", 1)
}

/// "Today", "Yesterday" or the date.
pub fn day_label(day: CalendarDate, today: CalendarDate) -> String {
    if day == today {
        "Today".into()
    } else if CalendarDate::from_unix(today.to_unix() - 86_400) == Some(day) {
        "Yesterday".into()
    } else {
        day.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// December 28, 2026, 23:30 UTC.
    const LATE: UnixTime = 1_798_500_600;

    #[test]
    fn days_and_times_follow_the_clock_of_the_pc() {
        let (east, west) = (|_| 3_600, |_| -5 * 3_600);
        assert_eq!(day_at(LATE, east).day(), 29);
        assert_eq!(time_at(LATE, east), "00:30");
        assert_eq!(day_at(LATE, west).day(), 28);
        assert_eq!(time_at(LATE, west), "18:30");
        assert_eq!(time_at(-60, |_| 0), "23:59");
        // The offset is asked for the moment itself, as daylight saving needs.
        let summer = |at: UnixTime| if at < LATE { 7_200 } else { 3_600 };
        assert_eq!((time_at(LATE - 3_600, summer), time_at(LATE, summer)), ("00:30".into(), "00:30".into()));
    }

    #[test]
    fn today_and_yesterday_are_named() {
        let day = |at| day_at(at, |_| 3_600);
        let today = day(LATE);
        assert_eq!(day_label(day(LATE - 60), today), "Today");
        assert_eq!(day_label(day(LATE - 86_400), today), "Yesterday");
        assert_eq!(day_label(day(LATE - 3 * 86_400), today), "December 26, 2026");
    }
}
