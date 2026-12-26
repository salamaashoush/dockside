use std::ops::Range;
use std::sync::Arc;

use jiff::Timestamp;
use serde_json::{Map, Value};

use super::ansi::{self, AnsiStyle};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
  Trace,
  Debug,
  Info,
  Warn,
  Error,
}

impl Level {
  fn named(name: &str) -> Option<Self> {
    Some(match name.to_ascii_lowercase().as_str() {
      "trace" | "trc" | "verbose" => Self::Trace,
      "debug" | "dbg" => Self::Debug,
      "info" | "inf" | "information" | "notice" | "log" => Self::Info,
      "warn" | "wrn" | "warning" => Self::Warn,
      "error" | "err" | "eror" | "fatal" | "ftl" | "panic" | "critical" | "crit" | "alert" | "emerg" | "emergency"
      | "severe" => Self::Error,
      _ => return None,
    })
  }

  /// Bunyan and pino count in tens.
  fn numbered(number: u64) -> Option<Self> {
    Some(match number {
      10 => Self::Trace,
      20 => Self::Debug,
      30 => Self::Info,
      40 => Self::Warn,
      50 | 60 => Self::Error,
      _ => return None,
    })
  }

  fn label(self) -> &'static str {
    match self {
      Self::Trace => "TRACE",
      Self::Debug => "DEBUG",
      Self::Info => "INFO",
      Self::Warn => "WARN",
      Self::Error => "ERROR",
    }
  }
}

/// What a part of a line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
  /// Says how bad it is.
  Level,
  Name,
  Text,
  Number,
  Link,
  /// The program chose how it looks.
  Styled(AnsiStyle),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
  pub at: Option<Timestamp>,
  pub source: Option<Arc<str>>,
  pub level: Option<Level>,
  /// What to show. Lines of JSON are brought into the shape of others.
  pub text: Arc<str>,
  /// In order, without overlaps.
  pub marks: Vec<(Range<usize>, Mark)>,
  /// What was written, without colors.
  pub raw: Arc<str>,
}

const LEVEL_NAMES: [&str; 6] = ["level", "severity", "lvl", "loglevel", "log.level", "levelname"];
const MESSAGE_NAMES: [&str; 3] = ["msg", "message", "event"];
const TIME_NAMES: [&str; 6] = ["time", "ts", "timestamp", "@timestamp", "t", "asctime"];

impl LogLine {
  /// Read one line, which may begin with the time the engine got it.
  pub fn parse(line: &str, source: Option<Arc<str>>) -> Self {
    let (at, line) = match line.split_once(' ') {
      Some((at, rest)) if at.len() >= 20 && at.as_bytes()[10] == b'T' => match at.parse::<Timestamp>() {
        Ok(at) => (Some(at), rest),
        Err(_) => (None, line),
      },
      // An empty line has nothing after the time.
      None if line.len() >= 20 => match line.parse::<Timestamp>() {
        Ok(at) => (Some(at), ""),
        Err(_) => (None, line),
      },
      _ => (None, line),
    };
    // A carriage return goes back to the start, to write over what is there.
    let last = line.rsplit('\r').find(|part| !part.is_empty()).unwrap_or_default();
    let (text, styles) = ansi::plain(last);
    let raw: Arc<str> = text.into();
    let line = Self {
      at,
      source,
      level: None,
      text: Arc::clone(&raw),
      marks: Vec::new(),
      raw,
    };
    if let Some(fields) = fields(&line.raw) {
      return line.with_fields(fields);
    }
    line.with_words(&styles)
  }

  /// Whether there is more to it than what is shown.
  pub fn has_fields(&self) -> bool {
    !Arc::ptr_eq(&self.text, &self.raw)
  }

  /// Whether it goes on from the line before, as stack traces do.
  pub fn is_continued(&self) -> bool {
    self.level.is_none() && (self.text.starts_with([' ', '}', ')']) || self.text.starts_with("Caused by"))
  }

  fn with_words(mut self, styles: &[(Range<usize>, AnsiStyle)]) -> Self {
    let level = level_in(&self.raw);
    self.level = level.as_ref().map(|(level, _)| *level);
    if styles.is_empty() {
      self.marks = words(&self.raw);
      if let Some((_, at)) = level {
        self
          .marks
          .retain(|(range, _)| range.end <= at.start || range.start >= at.end);
        let place = self.marks.partition_point(|(range, _)| range.start < at.start);
        self.marks.insert(place, (at, Mark::Level));
      }
    } else {
      let styles = styles.iter();
      self.marks = styles
        .map(|(range, style)| (range.clone(), Mark::Styled(*style)))
        .collect();
    }
    self
  }

  fn with_fields(mut self, fields: Vec<(String, Value)>) -> Self {
    let mut message = None;
    let mut rest = Vec::new();
    for (name, value) in fields {
      let lower = name.to_ascii_lowercase();
      let level = match &value {
        Value::String(name) => Level::named(name),
        Value::Number(number) => number.as_u64().and_then(Level::numbered),
        _ => None,
      };
      if self.level.is_none() && LEVEL_NAMES.contains(&lower.as_str()) && level.is_some() {
        self.level = level;
      } else if message.is_none() && MESSAGE_NAMES.contains(&lower.as_str()) && value.is_string() {
        message = value.as_str().map(str::to_string);
      } else if !(self.at.is_some() && TIME_NAMES.contains(&lower.as_str())) {
        rest.push((name, value));
      }
    }
    let mut text = String::new();
    let mut marks = Vec::new();
    if let Some(level) = self.level {
      text.push_str(level.label());
      marks.push((0..text.len(), Mark::Level));
    }
    if let Some(message) = message {
      separate(&mut text);
      text.push_str(&ansi::plain(&message.replace('\n', " ")).0);
    }
    for (name, value) in rest {
      separate(&mut text);
      let start = text.len();
      text.push_str(&name);
      marks.push((start..text.len(), Mark::Name));
      text.push('=');
      let start = text.len();
      let mark = match value {
        Value::String(value) => {
          text.push_str(&ansi::plain(&value.replace('\n', " ")).0);
          if is_number(&value) { Mark::Number } else { Mark::Text }
        }
        value => {
          text.push_str(&value.to_string());
          if value.is_object() || value.is_array() {
            Mark::Text
          } else {
            Mark::Number
          }
        }
      };
      if start < text.len() {
        marks.push((start..text.len(), mark));
      }
    }
    self.text = text.into();
    self.marks = marks;
    self
  }
}

fn separate(text: &mut String) {
  if !text.is_empty() {
    text.push(' ');
  }
}

/// The names and values of a line of JSON or `name=value`.
fn fields(line: &str) -> Option<Vec<(String, Value)>> {
  let line = line.trim();
  if line.starts_with('{') {
    let fields: Map<String, Value> = serde_json::from_str(line).ok()?;
    return (!fields.is_empty()).then(|| fields.into_iter().collect());
  }
  let fields = pairs(line)?;
  let is_known = |name: &str| LEVEL_NAMES.contains(&name) || MESSAGE_NAMES.contains(&name);
  let is_log = fields.len() > 1 && fields.iter().any(|(name, _)| is_known(name));
  is_log.then_some(fields)
}

/// `name=value name="some value"`, if there is nothing else.
fn pairs(line: &str) -> Option<Vec<(String, Value)>> {
  let mut pairs = Vec::new();
  let mut rest = line;
  while !rest.is_empty() {
    let (name, after) = rest.split_once('=')?;
    if name.is_empty() || name.contains(|c: char| c.is_whitespace() || c == '"') {
      return None;
    }
    let end = if let Some(quoted) = after.strip_prefix('"') {
      let mut is_escaped = false;
      let close = quoted.find(|c| {
        let closes = c == '"' && !is_escaped;
        is_escaped = c == '\\' && !is_escaped;
        closes
      })?;
      close + 2
    } else {
      after.find(' ').unwrap_or(after.len())
    };
    let value = &after[..end];
    // What isn't text in quotes is taken as it is.
    let value = serde_json::from_str::<String>(value).unwrap_or_else(|_| value.to_string());
    pairs.push((name.to_string(), Value::String(value)));
    rest = after[end..].trim_start();
  }
  Some(pairs)
}

/// How far into a line its level is looked for.
const LEVEL_WITHIN: usize = 120;

/// The level a line names, and where.
fn level_in(line: &str) -> Option<(Level, Range<usize>)> {
  // Kubernetes and Go programs write `E1226 12:00:00.000000`.
  let bytes = line.as_bytes();
  if bytes.len() > 6 && bytes[1..5].iter().all(u8::is_ascii_digit) && bytes[5] == b' ' {
    let level = match bytes[0] {
      b'I' => Some(Level::Info),
      b'W' => Some(Level::Warn),
      b'E' | b'F' => Some(Level::Error),
      _ => None,
    };
    if let Some(level) = level {
      return Some((level, 0..1));
    }
  }
  let mut start = None;
  for (at, c) in line.char_indices().chain([(line.len(), ' ')]) {
    if c.is_ascii_alphabetic() {
      start.get_or_insert(at);
      continue;
    }
    let Some(word) = start.take() else {
      if at > LEVEL_WITHIN {
        break;
      }
      continue;
    };
    let range = word..at;
    let Some(level) = Level::named(&line[range.clone()]) else {
      continue;
    };
    let before = line[..word].chars().next_back();
    // An ordinary word such as "error" in a sentence says little.
    let is_upper = line[range.clone()].bytes().all(|byte| byte.is_ascii_uppercase());
    let is_marked = matches!(before, Some('[' | '<' | '(')) || line[..word].ends_with("level=");
    let is_first = before.is_none() && c == ':';
    if is_upper || is_marked || is_first {
      return Some((level, range));
    }
  }
  None
}

/// Whether `text` is a number, an address, a time or an amount.
fn is_number(text: &str) -> bool {
  let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
  text.len() - digits.len() <= 3
    && digits.starts_with(|c: char| c.is_ascii_digit())
    && digits.chars().all(|c| c.is_ascii_digit() || ".:,".contains(c))
}

/// Quoted text, numbers, links and names of values.
fn words(line: &str) -> Vec<(Range<usize>, Mark)> {
  let mut marks = Vec::new();
  let mut at = 0;
  while let Some(c) = line[at..].chars().next() {
    let rest = &line[at..];
    if c == '"' {
      let Some(end) = rest[1..].find('"') else {
        break;
      };
      marks.push((at..at + end + 2, Mark::Text));
      at += end + 2;
      continue;
    }
    if rest.starts_with("http://") || rest.starts_with("https://") {
      let end = rest.find(|c: char| c.is_whitespace() || "\"'<>)],".contains(c));
      let end = at + end.unwrap_or(rest.len());
      marks.push((at..end, Mark::Link));
      at = end;
      continue;
    }
    let is_word = |c: char| c.is_alphanumeric() || "_-.:%/@".contains(c);
    if !is_word(c) {
      at += c.len_utf8();
      continue;
    }
    let end = at + rest.find(|c| !is_word(c)).unwrap_or(rest.len());
    let word = line[at..end].trim_end_matches([':', '.']);
    if line[end..].starts_with('=') {
      marks.push((at..end, Mark::Name));
    } else if is_number(word) {
      marks.push((at..at + word.len(), Mark::Number));
    }
    at = end;
  }
  marks
}

#[cfg(test)]
mod tests {
  use super::*;

  fn read(line: &str) -> LogLine {
    LogLine::parse(line, None)
  }

  fn marked(line: &LogLine) -> Vec<(&str, Mark)> {
    let marks = line.marks.iter();
    marks.map(|(range, mark)| (&line.text[range.clone()], *mark)).collect()
  }

  #[test]
  fn the_time_of_the_engine_is_kept_apart() {
    let line = read("2026-12-26T01:30:45.391175236Z hello there");
    assert_eq!(&*line.text, "hello there");
    assert_eq!(line.at.unwrap().as_second(), 1_798_248_645);
    assert_eq!(&*read("2026-12-26T01:30:45.391175236Z").text, "");
    let own = read("2026-12-26 01:30:45 hello");
    assert_eq!((own.at, &*own.text), (None, "2026-12-26 01:30:45 hello"));
  }

  #[test]
  fn levels_are_found_where_programs_put_them() {
    for (line, level) in [
      ("ERROR: boom", Some(Level::Error)),
      ("2026/12/26 01:30:45 [notice] 1#1: start", Some(Level::Info)),
      ("12:00:01.123 [main] WARN  c.a.Pool - slow", Some(Level::Warn)),
      ("E1226 12:00:00.000000 1 main.go:1] x", Some(Level::Error)),
      ("time=\"x\" level=warning some text", Some(Level::Warn)),
      ("error: no such file", Some(Level::Error)),
      ("0 errors, no warning and an error here", None),
      ("GET /info HTTP/1.1", None),
      ("", None),
    ] {
      assert_eq!(read(line).level, level, "{line}");
    }
  }

  #[test]
  fn json_reads_like_any_other_line() {
    let line = read(r#"2026-12-26T01:30:45Z {"level":"warn","msg":"slow query","took":412,"time":"x","db":"shop"}"#);
    assert_eq!(line.level, Some(Level::Warn));
    assert!(line.has_fields());
    assert!(line.text.starts_with("WARN slow query "), "{}", line.text);
    assert!(line.text.contains("took=412") && line.text.contains("db=shop"));
    assert!(!line.text.contains("time="));
    assert!(line.raw.starts_with('{'));
    assert_eq!(read(r#"{"level":50,"msg":"x"}"#).level, Some(Level::Error));
    assert!(!read("{not json}").has_fields());
  }

  #[test]
  fn pairs_are_read_too() {
    let line = read(r#"level=info msg="listening on \"web\"" port=80"#);
    assert_eq!(&*line.text, "INFO listening on \"web\" port=80");
    assert_eq!(line.level, Some(Level::Info));
    assert!(!read("a=1 b=2").has_fields());
    assert!(!read("level=info and more text").has_fields());
  }

  #[test]
  fn parts_of_plain_lines_are_told_apart() {
    let line = read(r#"10.0.0.1 "GET / HTTP" 200 12ms id=a1 see https://example.com/x, v1.2 é"#);
    assert_eq!(
      marked(&line),
      [
        ("10.0.0.1", Mark::Number),
        ("\"GET / HTTP\"", Mark::Text),
        ("200", Mark::Number),
        ("12ms", Mark::Number),
        ("id", Mark::Name),
        ("https://example.com/x", Mark::Link),
      ]
    );
    assert_eq!(
      marked(&read("INFO 5 left")),
      [("INFO", Mark::Level), ("5", Mark::Number)]
    );
  }

  #[test]
  fn a_line_written_over_shows_its_end() {
    assert_eq!(&*read("10%\r50%\r100%\r").text, "100%");
  }

  #[test]
  fn stack_traces_belong_to_what_is_above() {
    assert!(read("    at main (app.js:1)").is_continued());
    assert!(!read("ready").is_continued());
  }
}
