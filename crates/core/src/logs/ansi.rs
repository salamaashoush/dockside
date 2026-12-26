//! Terminal colors, apart from the text they are in.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnsiColor {
  /// One of the sixteen that themes choose.
  Named(u8),
  Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AnsiStyle {
  pub color: Option<AnsiColor>,
  pub is_bold: bool,
  pub is_faint: bool,
  pub is_italic: bool,
  pub is_underlined: bool,
}

fn indexed(index: u8) -> AnsiColor {
  match index {
    0..16 => AnsiColor::Named(index),
    16..232 => {
      let level = |part: u8| if part == 0 { 0 } else { 55 + part * 40 };
      let index = index - 16;
      AnsiColor::Rgb(level(index / 36), level(index / 6 % 6), level(index % 6))
    }
    232.. => {
      let gray = 8 + (index - 232) * 10;
      AnsiColor::Rgb(gray, gray, gray)
    }
  }
}

impl AnsiStyle {
  /// Follow the parameters of one `ESC [ … m`.
  fn apply(&mut self, parameters: &str) {
    let mut codes = parameters.split([';', ':']).map(|code| code.parse::<u8>().unwrap_or(0));
    while let Some(code) = codes.next() {
      match code {
        0 => *self = Self::default(),
        1 => self.is_bold = true,
        2 => self.is_faint = true,
        3 => self.is_italic = true,
        4 => self.is_underlined = true,
        22 => (self.is_bold, self.is_faint) = (false, false),
        23 => self.is_italic = false,
        24 => self.is_underlined = false,
        30..=37 => self.color = Some(AnsiColor::Named(code - 30)),
        90..=97 => self.color = Some(AnsiColor::Named(code - 82)),
        39 => self.color = None,
        38 | 48 => {
          let color = match codes.next() {
            Some(5) => codes.next().map(indexed),
            Some(2) => match (codes.next(), codes.next(), codes.next()) {
              (Some(r), Some(g), Some(b)) => Some(AnsiColor::Rgb(r, g, b)),
              _ => None,
            },
            _ => None,
          };
          if code == 38 {
            self.color = color;
          }
        }
        _ => {}
      }
    }
  }
}

/// `text` as a terminal would show it in one line, and the styles in it.
pub fn plain(text: &str) -> (String, Vec<(Range<usize>, AnsiStyle)>) {
  let mut shown = String::with_capacity(text.len());
  let mut styles = Vec::new();
  let mut style = AnsiStyle::default();
  let mut since = 0;
  let mut chars = text.chars().peekable();
  let mut close = |style: AnsiStyle, since: usize, end: usize| {
    if style != AnsiStyle::default() && since < end {
      styles.push((since..end, style));
    }
  };
  while let Some(c) = chars.next() {
    match c {
      '\x1b' => match chars.next() {
        Some('[') => {
          let mut parameters = String::new();
          for c in chars.by_ref() {
            if ('\x40'..='\x7e').contains(&c) {
              if c == 'm' {
                close(style, since, shown.len());
                since = shown.len();
                style.apply(&parameters);
              }
              break;
            }
            parameters.push(c);
          }
        }
        // Titles and links, which end with a bell or `ESC \`.
        Some(']') => {
          while let Some(c) = chars.next() {
            if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
              break;
            }
          }
        }
        _ => {}
      },
      '\t' => {
        let column = shown.chars().count();
        shown.extend(std::iter::repeat_n(' ', 8 - column % 8));
      }
      c if c.is_control() => {}
      c => shown.push(c),
    }
  }
  close(style, since, shown.len());
  (shown, styles)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn colors_are_taken_out_of_the_text() {
    let (text, styles) = plain("\x1b[1;31mERR\x1b[0m é \x1b[38;5;196mx\x1b[38;2;1;2;3my");
    assert_eq!(text, "ERR é xy");
    let red = AnsiStyle {
      color: Some(AnsiColor::Named(1)),
      is_bold: true,
      ..AnsiStyle::default()
    };
    let rgb = |r, g, b| AnsiStyle {
      color: Some(AnsiColor::Rgb(r, g, b)),
      ..AnsiStyle::default()
    };
    assert_eq!(styles, [(0..3, red), (7..8, rgb(255, 0, 0)), (8..9, rgb(1, 2, 3))]);
  }

  #[test]
  fn what_isnt_text_is_left_out() {
    assert_eq!(plain("a\x1b[2Kb\x1b]0;title\x07c\x1b]8;;x\x1b\\d\x08").0, "abcd");
    assert_eq!(plain("a\tb").0, "a       b");
    assert_eq!(plain("cut \x1b[3").0, "cut ");
  }
}
