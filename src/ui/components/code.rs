//! Editors for code, and the colors of JSON.
//!
//! The kit's highlighter gives names and texts of JSON one color, though
//! telling them apart is most of reading it.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::{
  EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, InputHighlighterFactory, Rope,
};
use gpui_kit::{Context, HighlightStyle, SharedString, Window};

/// An editor that shows `language` in color.
pub fn code_editor(language: &'static str, window: &mut Window, cx: &mut Context<'_, EditorState>) -> EditorState {
  let mut editor = EditorState::new(window, cx).language(language);
  if language == "json" {
    let factory: InputHighlighterFactory = Rc::new(|_| Some(Box::new(JsonHighlighter::default())));
    editor.set_highlighter_factory(factory, cx);
  }
  editor
}

type Token = (Range<usize>, &'static str);

/// The colored parts of `text`, in order. Works for unfinished JSON too.
pub fn json_tokens(text: &str) -> Vec<Token> {
  let bytes = text.as_bytes();
  let mut tokens = Vec::new();
  let mut at = 0;
  while let Some(&byte) = bytes.get(at) {
    let start = at;
    let name = match byte {
      b'"' => {
        at = end_of_text(bytes, at);
        let next = bytes[at..].iter().find(|byte| !byte.is_ascii_whitespace());
        if next == Some(&b':') { "property" } else { "string" }
      }
      b'-' | b'0'..=b'9' => {
        at += run(&bytes[at..], |byte| {
          byte.is_ascii_alphanumeric() || b"+-.".contains(&byte)
        });
        "number"
      }
      b'a'..=b'z' => {
        at += run(&bytes[at..], |byte| byte.is_ascii_alphanumeric());
        "constant"
      }
      b'{' | b'}' | b'[' | b']' | b',' | b':' => {
        at += 1;
        "punctuation"
      }
      _ => {
        at += 1;
        continue;
      }
    };
    tokens.push((start..at, name));
  }
  tokens
}

fn run(bytes: &[u8], belongs: impl Fn(u8) -> bool) -> usize {
  bytes.iter().position(|byte| !belongs(*byte)).unwrap_or(bytes.len())
}

/// Where the text that begins at `start` ends. A line break ends it too.
fn end_of_text(bytes: &[u8], start: usize) -> usize {
  let mut at = start + 1;
  while let Some(byte) = bytes.get(at) {
    match byte {
      b'"' => return at + 1,
      b'\n' => return at,
      // What is escaped may be a character of several bytes, whose later
      // ones are none of these.
      b'\\' => at += 2,
      _ => at += 1,
    }
  }
  bytes.len()
}

/// Lines between which something can be folded away.
fn folds(text: &str, tokens: &[Token]) -> Vec<FoldRange> {
  let mut open = Vec::new();
  let mut folds = Vec::new();
  let (mut line, mut seen) = (0, 0);
  for (range, _) in tokens {
    line += text[seen..range.start].matches('\n').count();
    seen = range.start;
    match text.as_bytes()[range.start] {
      b'{' | b'[' => open.push(line),
      b'}' | b']' => {
        if let Some(start) = open.pop().filter(|start| line > start + 1) {
          folds.push(FoldRange::new(start, line));
        }
      }
      _ => {}
    }
  }
  folds.sort_by_key(|fold| fold.start_line);
  folds.dedup_by_key(|fold| fold.start_line);
  folds
}

/// Many themes leave names as they are, and nearly all color tags, which is
/// what names in YAML are shown as.
fn style_of(name: &str, colors: &dyn HighlightStyleResolver) -> HighlightStyle {
  let name = if name == "property" { "tag" } else { name };
  colors.style(name).unwrap_or_default()
}

#[derive(Default)]
struct JsonHighlighter {
  tokens: Vec<Token>,
  folds: Vec<FoldRange>,
}

impl InputHighlighter for JsonHighlighter {
  fn language(&self) -> SharedString {
    "json".into()
  }

  fn update(
    &mut self,
    _: Option<InputEdit>,
    text: &Rope,
    folding: bool,
    _: &mut Window,
    _: &mut Context<'_, EditorState>,
  ) {
    let text = text.to_string();
    self.tokens = json_tokens(&text);
    self.folds = if folding {
      folds(&text, &self.tokens)
    } else {
      Vec::new()
    };
  }

  fn styles(&self, range: &Range<usize>, colors: &dyn HighlightStyleResolver) -> Vec<(Range<usize>, HighlightStyle)> {
    let first = self.tokens.partition_point(|(token, _)| token.end <= range.start);
    let mut styles = Vec::new();
    let mut at = range.start;
    for (token, name) in self.tokens[first..]
      .iter()
      .take_while(|(token, _)| token.start < range.end)
    {
      let (start, end) = (token.start.max(range.start), token.end.min(range.end));
      if at < start {
        styles.push((at..start, HighlightStyle::default()));
      }
      styles.push((start..end, style_of(name, colors)));
      at = end;
    }
    if at < range.end {
      styles.push((at..range.end, HighlightStyle::default()));
    }
    styles
  }

  fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
    self.folds.clone()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn named(text: &str) -> Vec<(&str, &str)> {
    let tokens = json_tokens(text).into_iter();
    let tokens = tokens.filter(|(_, name)| *name != "punctuation");
    tokens.map(|(range, name)| (&text[range], name)).collect()
  }

  #[test]
  fn names_differ_from_texts() {
    assert_eq!(
      named(r#"{"a\"b" : "c:d", "n": -1.5e3, "t": true, "z": null}"#),
      [
        (r#""a\"b""#, "property"),
        (r#""c:d""#, "string"),
        (r#""n""#, "property"),
        ("-1.5e3", "number"),
        (r#""t""#, "property"),
        ("true", "constant"),
        (r#""z""#, "property"),
        ("null", "constant"),
      ]
    );
  }

  #[test]
  fn unfinished_and_foreign_text_is_no_problem() {
    assert_eq!(named("{\"é\n1"), [("\"é", "string"), ("1", "number")]);
    assert_eq!(named("\"\\"), [("\"\\", "string")]);
    assert_eq!(named("\"\\é\""), [("\"\\é\"", "string")]);
  }

  #[test]
  fn blocks_of_several_lines_fold() {
    let text = "{\n  \"a\": [\n    1\n  ],\n  \"b\": {}\n}";
    let lines: Vec<_> = folds(text, &json_tokens(text))
      .iter()
      .map(|fold| (fold.start_line, fold.end_line))
      .collect();
    assert_eq!(lines, [(0, 5), (1, 3)]);
  }
}
