//! YAML for Kubernetes manifests, kubeconfig files and Colima profiles.

use anyhow::Result;
use serde::{Serialize, de::DeserializeOwned};

/// Parse YAML, keeping ambiguous scalars as the text the user wrote. kubectl
/// and Colima read these files too, and an untyped `0755` or `1_000` must not
/// come back as a different number.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T> {
  let options = serde_saphyr::options! {
    leading_zero_numbers_as_strings: true,
    allow_numeric_underscores: false,
    lowercase_radix_prefixes_only: true,
    null_as_string: true,
  };
  Ok(serde_saphyr::from_str_with_options(text, options)?)
}

/// Serialize without folding long lines, so certificates and command
/// arguments stay on one line. Strings that YAML 1.1 readers would mistake
/// for another type are quoted.
pub fn to_string<T: Serialize>(value: &T) -> Result<String> {
  let options = serde_saphyr::ser_options! { folded_wrap_chars: usize::MAX };
  Ok(serde_saphyr::to_string_with_options(value, options)?)
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::{Value, json};

  #[test]
  fn untyped_values_survive_a_round_trip() {
    let value = json!({
      "token": "0123456789",
      "mode": "0755",
      "answer": "yes",
      "empty": "",
      "count": 3,
      "enabled": true,
      "nothing": null,
      "cert": "QUJD".repeat(60),
      "args": ["--flag", "a b c ".repeat(30).trim_end()],
      "script": "line one\nline two\n",
      "list": [],
    });
    let text = to_string(&value).unwrap();
    assert_eq!(from_str::<Value>(&text).unwrap(), value, "{text}");
  }

  #[test]
  fn unquoted_numeric_looking_text_stays_text() {
    let value: Value = from_str("token: 0123\nmode: 1_000\n").unwrap();
    assert_eq!(value, json!({ "token": "0123", "mode": "1_000" }));
  }

  #[test]
  fn key_order_is_kept() {
    let text = "zebra: 1\napple: 2\n";
    assert_eq!(to_string(&from_str::<Value>(text).unwrap()).unwrap(), text);
  }
}
