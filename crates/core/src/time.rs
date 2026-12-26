//! Timestamps as Docker reports them and as the UI shows them.

use jiff::{Timestamp, tz::TimeZone};

pub fn parse(text: &str) -> Option<Timestamp> {
  text.parse().ok()
}

pub fn from_unix(seconds: i64) -> Option<Timestamp> {
  Timestamp::from_second(seconds).ok()
}

/// Date and time in the user's time zone.
pub fn format_local(at: Timestamp) -> String {
  at.to_zoned_datetime(TimeZone::system())
    .strftime("%Y-%m-%d %H:%M:%S")
    .to_string()
}

/// Time of the day in the user's time zone.
pub fn format_clock(at: Timestamp) -> String {
  at.to_zoned_datetime(TimeZone::system())
    .strftime("%H:%M:%S")
    .to_string()
}

/// Rough age such as `3 days ago`.
pub fn format_age(at: Timestamp, now: Timestamp) -> String {
  const MINUTE: i64 = 60;
  const HOUR: i64 = 60 * MINUTE;
  const DAY: i64 = 24 * HOUR;
  let seconds = now.as_second() - at.as_second();
  let (count, unit) = match seconds {
    s if s >= 365 * DAY => (s / (365 * DAY), "year"),
    s if s >= 30 * DAY => (s / (30 * DAY), "month"),
    s if s >= DAY => (s / DAY, "day"),
    s if s >= HOUR => (s / HOUR, "hour"),
    s if s >= MINUTE => (s / MINUTE, "minute"),
    _ => return "just now".into(),
  };
  let plural = if count == 1 { "" } else { "s" };
  format!("{count} {unit}{plural} ago")
}

/// Time between two moments, such as `3d 4h`.
pub fn format_span(from: Timestamp, to: Timestamp) -> String {
  let seconds = (to.as_second() - from.as_second()).max(0);
  let units = [
    (seconds / 86_400, "d"),
    (seconds / 3600 % 24, "h"),
    (seconds / 60 % 60, "m"),
    (seconds % 60, "s"),
  ];
  let parts = units.iter().skip_while(|(count, _)| *count == 0).take(2);
  let parts: Vec<String> = parts
    .filter(|(count, _)| *count > 0)
    .map(|(count, unit)| format!("{count}{unit}"))
    .collect();
  if parts.is_empty() { "0s".into() } else { parts.join(" ") }
}

/// How long something took, such as `0.4s`, `12s` or `3m 5s`.
#[allow(clippy::cast_possible_truncation, reason = "seconds of anything that ended fit")]
pub fn format_seconds(seconds: f64) -> String {
  if seconds < 9.95 {
    return format!("{seconds:.1}s");
  }
  let start = Timestamp::UNIX_EPOCH;
  match from_unix(seconds.round() as i64) {
    Some(end) => format_span(start, end),
    None => format!("{seconds:.0}s"),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn short_times_have_a_fraction() {
    assert_eq!(format_seconds(0.04), "0.0s");
    assert_eq!(format_seconds(1.26), "1.3s");
    assert_eq!(format_seconds(9.96), "10s");
    assert_eq!(format_seconds(185.2), "3m 5s");
  }

  #[test]
  fn parses_docker_timestamps() {
    let utc = parse("2026-10-08T21:39:00.123456789Z").unwrap();
    assert_eq!(utc, parse("2026-10-08T23:39:00.123456789+02:00").unwrap());
    assert_eq!(parse(""), None);
  }

  #[test]
  fn spans_name_the_two_largest_units() {
    let span = |seconds| format_span(from_unix(0).unwrap(), from_unix(seconds).unwrap());
    assert_eq!(span(0), "0s");
    assert_eq!(span(125), "2m 5s");
    assert_eq!(span(3600), "1h");
    assert_eq!(span(86_400 + 59), "1d");
    assert_eq!(span(3 * 86_400 + 4 * 3600 + 7), "3d 4h");
  }

  #[test]
  fn ages_use_the_largest_whole_unit() {
    let now = from_unix(100_000_000).unwrap();
    let ago = |seconds: i64| format_age(from_unix(100_000_000 - seconds).unwrap(), now);
    assert_eq!(ago(0), "just now");
    assert_eq!(ago(-30), "just now");
    assert_eq!(ago(60), "1 minute ago");
    assert_eq!(ago(2 * 3600), "2 hours ago");
    assert_eq!(ago(86_400), "1 day ago");
    assert_eq!(ago(45 * 86_400), "1 month ago");
    assert_eq!(ago(800 * 86_400), "2 years ago");
  }
}
