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

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parses_docker_timestamps() {
    let utc = parse("2026-10-08T21:39:00.123456789Z").unwrap();
    assert_eq!(utc, parse("2026-10-08T23:39:00.123456789+02:00").unwrap());
    assert_eq!(parse(""), None);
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
