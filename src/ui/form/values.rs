//! What was filled in, and turning it into something to act on.

use std::collections::HashMap;
use std::fmt::Display;
use std::ops::RangeInclusive;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
  Text(String),
  Switch(bool),
  /// One text per column. A switch that is on has any text at all.
  Rows(Vec<Vec<String>>),
}

pub type Values = HashMap<&'static str, Value>;

/// What is wrong, by the field it is wrong with.
pub type Errors = Vec<(&'static str, String)>;

/// Reads values, and remembers everything that is wrong with them.
pub struct Reader<'a> {
  values: &'a Values,
  errors: Errors,
}

impl<'a> Reader<'a> {
  pub fn new(values: &'a Values) -> Self {
    Self {
      values,
      errors: Vec::new(),
    }
  }

  /// `value`, unless something was wrong.
  pub fn finish<T>(self, value: T) -> Result<T, Errors> {
    if self.errors.is_empty() {
      Ok(value)
    } else {
      Err(self.errors)
    }
  }

  pub fn reject(&mut self, key: &'static str, why: impl Into<String>) {
    self.errors.push((key, why.into()));
  }

  pub fn text(&self, key: &str) -> String {
    match self.values.get(key) {
      Some(Value::Text(text)) => text.trim().to_string(),
      _ => String::new(),
    }
  }

  pub fn optional(&self, key: &str) -> Option<String> {
    Some(self.text(key)).filter(|text| !text.is_empty())
  }

  pub fn required(&mut self, key: &'static str) -> String {
    let text = self.text(key);
    if text.is_empty() {
      self.reject(key, "This is needed");
    }
    text
  }

  pub fn is_on(&self, key: &str) -> bool {
    matches!(self.values.get(key), Some(Value::Switch(true)))
  }

  /// What `read` makes of the text. `None` when it is empty or wrong.
  pub fn parse<T>(&mut self, key: &'static str, read: impl FnOnce(&str) -> Result<T, String>) -> Option<T> {
    let text = self.optional(key)?;
    read(&text).map_err(|why| self.reject(key, why)).ok()
  }

  pub fn number<T>(&mut self, key: &'static str, allowed: RangeInclusive<T>) -> Option<T>
  where
    T: FromStr + PartialOrd + Display,
  {
    self.parse(key, |text| number(text, &allowed))
  }

  /// The words of a command, as a shell would tell them apart.
  pub fn words(&mut self, key: &'static str) -> Option<Vec<String>> {
    self.parse(key, |text| {
      shell_words::split(text).map_err(|_| "A quote isn't closed".to_string())
    })
  }

  /// Rows with anything in them.
  pub fn rows(&self, key: &str) -> Vec<Vec<String>> {
    match self.values.get(key) {
      Some(Value::Rows(rows)) => rows.clone(),
      _ => Vec::new(),
    }
  }

  /// Rows of a name and its value. A name is needed, and only once.
  pub fn pairs(&mut self, key: &'static str) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for row in self.rows(key) {
      let [name, value] = [0, 1].map(|ix| row.get(ix).cloned().unwrap_or_default());
      let name = name.trim().to_string();
      if name.is_empty() {
        self.reject(key, format!("“{value}” has no name"));
      } else if pairs.iter().any(|(other, _)| *other == name) {
        self.reject(key, format!("{name} is there twice"));
      } else {
        pairs.push((name, value));
      }
    }
    pairs
  }
}

pub fn number<T>(text: &str, allowed: &RangeInclusive<T>) -> Result<T, String>
where
  T: FromStr + PartialOrd + Display,
{
  let number = text.trim().parse::<T>().ok().filter(|number| allowed.contains(number));
  number.ok_or_else(|| format!("Enter a number from {} to {}", allowed.start(), allowed.end()))
}

/// A size such as `512m`, `1.5 GiB` or a number of bytes.
pub fn size(text: &str) -> Result<i64, String> {
  let text = text.trim().to_lowercase();
  let split = text
    .find(|c: char| !c.is_ascii_digit() && c != '.')
    .unwrap_or(text.len());
  let (number, unit) = text.split_at(split);
  let scale: i64 = match unit.trim() {
    "" | "b" => 1,
    "k" | "kb" | "kib" => 1 << 10,
    "m" | "mb" | "mib" => 1 << 20,
    "g" | "gb" | "gib" => 1 << 30,
    "t" | "tb" | "tib" => 1 << 40,
    _ => 0,
  };
  let number = number.parse::<f64>().ok().filter(|number| *number > 0. && scale > 0);
  #[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "fractions of a byte don't matter"
  )]
  let bytes = number.map(|number| (number * scale as f64) as i64);
  bytes.ok_or_else(|| "Write it like 512m or 2g".into())
}

/// The name of something in a cluster.
pub fn object_name(text: &str) -> Result<String, String> {
  let is_allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'.';
  let ends_well = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_alphanumeric);
  let bytes = text.as_bytes();
  if bytes.len() <= 253 && bytes.iter().copied().all(is_allowed) && ends_well(bytes.first()) && ends_well(bytes.last())
  {
    Ok(text.to_string())
  } else {
    Err("Use lowercase letters, digits and dashes, such as web-1".into())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn values(pairs: &[(&'static str, &str)]) -> Values {
    let pairs = pairs.iter();
    pairs
      .map(|(key, text)| (*key, Value::Text((*text).to_string())))
      .collect()
  }

  #[test]
  fn everything_wrong_is_told_at_once() {
    let values = values(&[("image", " "), ("cpus", "many"), ("command", "sh -c 'x")]);
    let mut read = Reader::new(&values);
    read.required("image");
    read.number("cpus", 1..=8);
    read.words("command");
    let wrong: Vec<&str> = read.finish(()).unwrap_err().iter().map(|(key, _)| *key).collect();
    assert_eq!(wrong, ["image", "cpus", "command"]);
  }

  #[test]
  fn commands_keep_their_quoted_words() {
    let values = values(&[("command", r#"sh -c "echo hi there""#)]);
    let words = Reader::new(&values).words("command").unwrap();
    assert_eq!(words, ["sh", "-c", "echo hi there"]);
  }

  #[test]
  fn sizes_are_understood_or_refused() {
    assert_eq!(size("512m"), Ok(512 << 20));
    assert_eq!(size("1.5 GiB"), Ok(3 << 29));
    assert_eq!(size("1024"), Ok(1024));
    for wrong in ["512x", "", "m", "0", "-1"] {
      assert!(size(wrong).is_err(), "{wrong}");
    }
  }

  #[test]
  fn pairs_need_distinct_names() {
    let row = |name: &str, value: &str| vec![name.to_string(), value.to_string()];
    let values = Values::from([("env", Value::Rows(vec![row("A", "1"), row("A", "2"), row("", "lost")]))]);
    let mut read = Reader::new(&values);
    assert_eq!(read.pairs("env"), [("A".to_string(), "1".to_string())]);
    assert_eq!(read.finish(()).unwrap_err().len(), 2);
  }

  #[test]
  fn object_names_follow_the_cluster() {
    assert!(object_name("web-1").is_ok());
    for wrong in ["Web", "-web", "web-", "we b", ""] {
      assert!(object_name(wrong).is_err(), "{wrong}");
    }
  }
}
