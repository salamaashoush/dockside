//! Text selection anchored to scrollback rows, so it stays on the same
//! content while the viewport moves.

use std::collections::HashMap;

use super::{TerminalCell, TerminalContent, TerminalLine};

/// A cell position: viewport column, and row counted from the top of the
/// scrollback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GridCell {
  pub col: usize,
  pub row: usize,
}

/// Inclusive cell range on one viewport row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowSpan {
  pub row: usize,
  pub start: usize,
  pub end: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Selection {
  anchor: GridCell,
  focus: GridCell,
  /// The mouse button is still held.
  pub dragging: bool,
  /// Rows seen while selected. Only the viewport is readable, so copying a
  /// selection taller than it depends on having kept them.
  captured: HashMap<usize, Vec<TerminalCell>>,
}

impl Selection {
  pub fn drag_from(cell: GridCell) -> Self {
    Self {
      dragging: true,
      ..Self::between(cell, cell)
    }
  }

  pub fn between(anchor: GridCell, focus: GridCell) -> Self {
    Self {
      anchor,
      focus,
      dragging: false,
      captured: HashMap::new(),
    }
  }

  /// The run of non-blank cells around `cell`.
  pub fn word_at(content: &TerminalContent, cell: GridCell) -> Option<Self> {
    let cells = &visible_line(content, cell.row)?.cells;
    if is_blank(cells.get(cell.col)?) {
      return None;
    }
    let start = cells[..cell.col].iter().rposition(is_blank).map_or(0, |i| i + 1);
    let end = cells[cell.col..]
      .iter()
      .position(is_blank)
      .map_or(cells.len(), |i| cell.col + i)
      - 1;
    Some(Self::between(
      GridCell { col: start, ..cell },
      GridCell { col: end, ..cell },
    ))
  }

  pub fn line_at(content: &TerminalContent, cell: GridCell) -> Option<Self> {
    let end = visible_line(content, cell.row)?
      .cells
      .iter()
      .rposition(|c| !is_blank(c))?;
    Some(Self::between(
      GridCell { col: 0, ..cell },
      GridCell { col: end, ..cell },
    ))
  }

  pub fn extend_to(&mut self, cell: GridCell) {
    self.focus = cell;
  }

  pub fn is_empty(&self) -> bool {
    self.anchor == self.focus
  }

  fn bounds(&self) -> (GridCell, GridCell) {
    if (self.anchor.row, self.anchor.col) <= (self.focus.row, self.focus.col) {
      (self.anchor, self.focus)
    } else {
      (self.focus, self.anchor)
    }
  }

  fn columns(&self, row: usize, last_col: usize) -> (usize, usize) {
    let (start, end) = self.bounds();
    (
      if row == start.row { start.col.min(last_col) } else { 0 },
      if row == end.row {
        end.col.min(last_col)
      } else {
        last_col
      },
    )
  }

  /// Remember the selected rows that are on screen now.
  pub fn capture(&mut self, content: &TerminalContent) {
    let (start, end) = self.bounds();
    for (i, line) in content.lines.iter().enumerate() {
      let row = content.top_row + i;
      if (start.row..=end.row).contains(&row) {
        self.captured.insert(row, line.cells.clone());
      }
    }
  }

  /// The parts of the selection inside the viewport.
  pub fn visible_spans(&self, content: &TerminalContent) -> Vec<RowSpan> {
    if self.is_empty() {
      return Vec::new();
    }
    let (first, last) = self.bounds();
    content
      .lines
      .iter()
      .enumerate()
      .filter(|(i, line)| (first.row..=last.row).contains(&(content.top_row + i)) && !line.cells.is_empty())
      .map(|(i, line)| {
        let (start, end) = self.columns(content.top_row + i, line.cells.len() - 1);
        RowSpan { row: i, start, end }
      })
      .collect()
  }

  pub fn text(&self) -> String {
    let (first, last) = self.bounds();
    (first.row..=last.row)
      .map(|row| {
        let Some(cells) = self.captured.get(&row).filter(|cells| !cells.is_empty()) else {
          return String::new();
        };
        let (start, end) = self.columns(row, cells.len() - 1);
        cells_text(&cells[start..=end]).trim_end().to_string()
      })
      .collect::<Vec<_>>()
      .join("\n")
  }
}

/// The web address at a cell, and where it is.
pub(super) fn link_at(content: &TerminalContent, cell: GridCell) -> Option<(RowSpan, String)> {
  const ENDS: &str = "\"'<>|`(){}[]";
  let line = visible_line(content, cell.row)?;
  let is_part = |cell: &TerminalCell| !is_blank(cell) && !ENDS.contains(cell.char);
  if !is_part(line.cells.get(cell.col)?) {
    return None;
  }
  let start = line.cells[..cell.col].iter().rposition(|cell| !is_part(cell));
  let start = start.map_or(0, |at| at + 1);
  let len = line.cells[start..].iter().take_while(|cell| is_part(cell)).count();
  let text = cells_text(&line.cells[start..start + len]);
  // Something may stand right before it, and punctuation after it.
  let at = text.find("https://").or_else(|| text.find("http://"))?;
  let before = text[..at].chars().count();
  let link = text[at..].trim_end_matches(['.', ',', ';', ':', '!', '?']);
  let span = RowSpan {
    row: cell.row - content.top_row,
    start: start + before,
    end: start + before + link.chars().count() - 1,
  };
  (span.start..=span.end)
    .contains(&cell.col)
    .then(|| (span, link.to_string()))
}

fn visible_line(content: &TerminalContent, row: usize) -> Option<&TerminalLine> {
  content.lines.get(row.checked_sub(content.top_row)?)
}

fn shown_char(cell: &TerminalCell) -> char {
  if cell.char == '\0' { ' ' } else { cell.char }
}

fn is_blank(cell: &TerminalCell) -> bool {
  shown_char(cell).is_whitespace()
}

fn cells_text(cells: &[TerminalCell]) -> String {
  let mut out = String::with_capacity(cells.len());
  for cell in cells {
    match &cell.cluster {
      Some(cluster) => out.push_str(cluster),
      None => out.push(shown_char(cell)),
    }
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;

  fn content(top_row: usize, lines: &[&str]) -> TerminalContent {
    TerminalContent {
      lines: lines
        .iter()
        .map(|text| TerminalLine {
          cells: text
            .chars()
            .map(|char| TerminalCell {
              char,
              ..TerminalCell::default()
            })
            .collect(),
        })
        .collect(),
      top_row,
      total_rows: top_row + lines.len(),
      ..TerminalContent::default()
    }
  }

  fn at(row: usize, col: usize) -> GridCell {
    GridCell { col, row }
  }

  #[test]
  fn copies_rows_that_scrolled_away() {
    let mut selection = Selection::between(at(10, 2), at(12, 1));
    selection.capture(&content(10, &["abcd", "efgh"]));
    selection.capture(&content(11, &["efgh", "ijkl"]));
    assert_eq!(selection.text(), "cd\nefgh\nij");
  }

  #[test]
  fn selecting_backwards_is_the_same_selection() {
    let screen = content(0, &["abcd", "efgh"]);
    let mut selection = Selection::between(at(1, 1), at(0, 2));
    selection.capture(&screen);
    assert_eq!(selection.text(), "cd\nef");
    assert_eq!(
      selection.visible_spans(&screen),
      [
        RowSpan {
          row: 0,
          start: 2,
          end: 3
        },
        RowSpan {
          row: 1,
          start: 0,
          end: 1
        }
      ]
    );
  }

  #[test]
  fn highlight_follows_the_content_when_scrolled() {
    let selection = Selection::between(at(10, 0), at(10, 1));
    assert_eq!(selection.visible_spans(&content(9, &["ab", "cd"]))[0].row, 1);
    assert_eq!(selection.visible_spans(&content(20, &["ab", "cd"])), []);
  }

  #[test]
  fn double_and_triple_click() {
    let screen = content(5, &["one two  "]);
    let mut word = Selection::word_at(&screen, at(5, 5)).unwrap();
    word.capture(&screen);
    assert_eq!(word.text(), "two");
    let mut line = Selection::line_at(&screen, at(5, 0)).unwrap();
    line.capture(&screen);
    assert_eq!(line.text(), "one two");
    assert!(Selection::word_at(&screen, at(5, 3)).is_none());
  }

  #[test]
  fn links_end_where_the_sentence_goes_on() {
    let screen = content(3, &["see (https://example.com/a?b=1). x"]);
    let (span, link) = link_at(&screen, at(3, 10)).unwrap();
    assert_eq!(link, "https://example.com/a?b=1");
    assert_eq!((span.row, span.start, span.end), (0, 5, 29));
    assert_eq!(link_at(&screen, at(3, 1)), None);
    assert_eq!(link_at(&screen, at(3, 31)), None);
  }
}
