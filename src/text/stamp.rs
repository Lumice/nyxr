//! Fluxer timestamps in the local time zone, using nyxr's 24-hour clock.

use super::Span;

const WEEK: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];

pub(super) fn parse(raw: &str) -> Option<(String, Span)> {
    let (number, style) = raw.split_once(':').unwrap_or((raw, "f"));
    let secs: i64 = number.parse().ok()?;
    if !number.bytes().all(|b| b.is_ascii_digit()) || !(1..=8_640_000_000_000).contains(&secs) {
        return None;
    }
    if style == "R" {
        let (label, next) = relative(secs, crate::now());
        return Some((label, Span::Time(secs, next)));
    }
    let (day, h, m, d, month, y) = crate::local(secs);
    let numeric = || format!("{y:04}-{:02}-{d:02}", month + 1);
    let short = || format!("{h:02}:{m:02}");
    let long = || format!("{}:{:02}", short(), secs % 60);
    let label = match style {
        "t" => short(),
        "T" => long(),
        "d" => numeric(),
        "D" => crate::date(secs),
        "f" => crate::full_time(secs),
        "F" => format!("{}, {}", WEEK[day.rem_euclid(7) as usize], crate::full_time(secs)),
        "s" => format!("{}, {}", numeric(), short()),
        "S" => format!("{}, {}", numeric(), long()),
        _ => return None,
    };
    Some((label, Span::Time(secs, 0)))
}

pub fn detail(secs: i64) -> String {
    format!("{}:{:02}", crate::full_time(secs), secs.rem_euclid(60))
}

/// The next change can be a year away. Stop at unit boundaries too, e.g.
/// seven days is one week even though it is less than two weeks.
fn relative(secs: i64, now: i64) -> (String, i64) {
    const DAY: i64 = 86400;
    let delta = (secs - now).abs();
    if delta == 0 {
        return ("now".into(), now + 1);
    }
    let mut limit = i64::MAX;
    for (unit, word) in [
        (365 * DAY, "year"),
        (30 * DAY, "month"),
        (7 * DAY, "week"),
        (DAY, "day"),
        (3600, "hour"),
        (60, "minute"),
        (1, "second"),
    ] {
        if delta >= unit {
            let count = delta / unit;
            let plural = if count == 1 { "" } else { "s" };
            return if secs > now {
                (format!("in {count} {word}{plural}"), secs - count * unit + 1)
            } else {
                (format!("{count} {word}{plural} ago"), secs + limit.min((count + 1) * unit))
            };
        }
        limit = unit;
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_use_the_local_day() {
        let secs = 1_700_000_003;
        let (day, h, m, d, month, year) = crate::local(secs);
        let date = format!("{year}-{:02}-{d:02}", month + 1);
        let clock = format!("{h:02}:{m:02}");
        let fmt = |style| parse(&format!("{secs}:{style}")).unwrap().0;
        assert_eq!(fmt("t"), clock);
        assert_eq!(fmt("T"), format!("{clock}:23"));
        assert_eq!(fmt("d"), date);
        assert_eq!(fmt("D"), crate::date(secs));
        assert_eq!(fmt("s"), format!("{date}, {clock}"));
        assert_eq!(fmt("S"), format!("{date}, {clock}:23"));
        assert_eq!(fmt("f"), parse(&secs.to_string()).unwrap().0);
        let weekday = if day == 19675 { "Tuesday" } else { "Wednesday" };
        assert_eq!(fmt("F"), format!("{weekday}, {}", crate::full_time(secs)));
        assert!(matches!(parse("123:R"), Some((_, Span::Time(123, next))) if next > 0));
        for bad in ["0", "-1", "+2", "8640000000001", "3:q", "3:", "3:t:f"] {
            assert!(parse(bad).is_none());
        }
    }

    #[test]
    fn relative_changes_only_when_the_words_do() {
        let day = 86400;
        assert_eq!(relative(60, 0), ("in 1 minute".into(), 1));
        assert_eq!(relative(60, 1), ("in 59 seconds".into(), 2));
        assert_eq!(relative(60, 60), ("now".into(), 61));
        assert_eq!(relative(60, 190), ("2 minutes ago".into(), 240));
        assert_eq!(relative(0, 29 * day), ("4 weeks ago".into(), 30 * day));
        assert_eq!(relative(0, 364 * day), ("12 months ago".into(), 365 * day));
    }
}
