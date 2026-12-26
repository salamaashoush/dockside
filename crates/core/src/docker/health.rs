//! Makes what a health check printed readable.

/// Columns of curl's progress meter.
const METER_COLUMNS: usize = 8;

fn is_meter(c: char) -> bool {
  c.is_ascii_digit() || " .:-kMG".contains(c)
}

/// What curl wrote among the numbers of its progress meter.
fn without_meter(text: &str) -> &str {
  let rest = text.trim_start_matches(is_meter);
  let meter = &text[..text.len() - rest.len()];
  if meter.split_whitespace().count() < METER_COLUMNS {
    return text;
  }
  // The last column may still follow what was written.
  match rest.rsplit_once("   ") {
    Some((written, end)) if end.chars().all(is_meter) => written.trim_end(),
    _ => rest,
  }
}

/// The output of a check without progress meters and overwritten lines.
pub fn readable_output(output: &str) -> String {
  let is_curl = output.contains("% Total") && output.contains("% Xferd");
  let mut lines = Vec::new();
  for line in output.lines() {
    if is_curl && (line.contains("% Total") || line.trim_start().starts_with("Dload")) {
      continue;
    }
    let mut written = line.split('\r').filter(|part| !part.trim().is_empty());
    if is_curl {
      lines.extend(written.map(without_meter).filter(|part| !part.trim().is_empty()));
    } else {
      // Each part was printed over the one before.
      lines.extend(written.next_back());
    }
  }
  lines.join("\n").trim().to_string()
}

#[cfg(test)]
mod tests {
  use super::*;

  const HEAD: &str = "  % Total    % Received % Xferd  Average Speed  Time    Time    Time   Current\n                                 Dload  Upload  Total   Spent   Left   Speed\n\r  0      0   0      0   0      0      0      0                              0";

  #[test]
  fn curl_says_only_what_it_fetched() {
    let row = "\r100    186 100    186   0      0 517.4k      0                              0";
    let after = format!("{HEAD}{row}{row}\n{{\"ok\":true}}");
    assert_eq!(readable_output(&after), "{\"ok\":true}");
    let among =
      format!("{HEAD}\r100    186 100    186   0      0 308.9k      0{{\"ok\":true}}                              0\n");
    assert_eq!(readable_output(&among), "{\"ok\":true}");
    assert_eq!(readable_output(&format!("{HEAD}{row}\n")), "");
  }

  #[test]
  fn numbers_that_are_the_answer_stay() {
    assert_eq!(
      readable_output("200\n1 2 3 4 5 6 7 8 9 ok"),
      "200\n1 2 3 4 5 6 7 8 9 ok"
    );
    assert_eq!(readable_output("10%\r50%\r100% done\n"), "100% done");
    assert_eq!(readable_output("  \n"), "");
  }
}
