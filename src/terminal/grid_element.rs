//! Custom GPUI element for the terminal grid.
//!
//! Renders a `TerminalContent` snapshot using:
//! - One `paint_quad` for the whole bounds (default bg)
//! - Merged background quads per run of same-colored adjacent cells (with
//!   `floor()` on x and `ceil()` on width so adjacent rects tile seamlessly)
//! - One `shape_line` per same-style text run, with `force_width = cell_width`
//!   so glyphs always land on the monospace grid regardless of the font's
//!   actual advance widths
//! - The cursor as a separate overlay quad after the grid pass (or, for the
//!   block style, as an inverted-color text run during the grid pass so the
//!   character on the cursor is still readable).
//!
//! This pattern is lifted from Zed's `TerminalElement`
//! (zed-industries/zed::crates/terminal_view/src/terminal_element.rs).

use std::panic;
use std::sync::Arc;

use gpui_kit::{
  App, Bounds, Element, ElementId, Font, FontFeatures, FontStyle, FontWeight, GlobalElementId, Hsla,
  InspectorElementId, LayoutId, Pixels, Point, Rgba, SharedString, Size, Style, TextAlign, TextRun, Window, fill, hsla,
  point, px, relative, size,
};

use super::TerminalContent;
use super::selection::RowSpan;
use crate::state::TerminalCursorStyle;

/// Live cell metrics published by [`TerminalGrid::prepaint`] each frame so
/// the parent view can convert window-space mouse coords back into cell
/// coords using the same metrics the grid actually painted with.
#[derive(Debug, Clone, Copy)]
pub struct GridMetrics {
  pub origin: Point<Pixels>,
  pub cell_width: Pixels,
  pub line_height: Pixels,
  pub cols: usize,
  pub rows: usize,
}

/// Render a `TerminalContent` snapshot inside its parent's bounds.
pub struct TerminalGrid {
  pub content: Arc<TerminalContent>,
  pub font_family: SharedString,
  pub font_size: Pixels,
  pub line_height_factor: f32,
  pub default_fg: Hsla,
  pub default_bg: Hsla,
  pub cursor_color: Hsla,
  pub cursor_style: TerminalCursorStyle,
  pub cursor_visible: bool,
  /// Called when layout yields a grid size other than the snapshot's.
  pub on_resize: Option<super::ResizeCallback>,
  pub selection: Vec<RowSpan>,
  pub selection_color: Hsla,
  pub search_matches: Vec<RowSpan>,
  pub search_match_color: Hsla,
  /// The match that was jumped to.
  pub current_match: Vec<RowSpan>,
  pub current_match_color: Hsla,
  /// An address that a click would open.
  pub link: Option<RowSpan>,
  /// Receives the metrics used this frame.
  pub metrics_sink: Arc<parking_lot::Mutex<Option<GridMetrics>>>,
}

/// Computed layout state for a single frame.
pub struct GridLayout {
  line_height: Pixels,
  bounds: Bounds<Pixels>,
  bg_runs: Vec<BgRun>,
  text_runs: Vec<TextRunSpec>,
  cursor_overlay: Option<CursorOverlay>,
  selection_rects: Vec<Bounds<Pixels>>,
  selection_color: Hsla,
  search_rects: Vec<Bounds<Pixels>>,
  search_color: Hsla,
  current_rects: Vec<Bounds<Pixels>>,
  link_rect: Option<Bounds<Pixels>>,
}

struct BgRun {
  bounds: Bounds<Pixels>,
  color: Hsla,
}

struct TextRunSpec {
  origin: Point<Pixels>,
  text: SharedString,
  run: TextRun,
}

struct CursorOverlay {
  bounds: Bounds<Pixels>,
  kind: TerminalCursorStyle,
  color: Hsla,
}

#[derive(Debug, Clone, PartialEq)]
struct CellAttrs {
  fg: Hsla,
  bold: bool,
  italic: bool,
  underline: bool,
  strikethrough: bool,
}

impl Element for TerminalGrid {
  type RequestLayoutState = ();
  type PrepaintState = GridLayout;

  fn id(&self) -> Option<ElementId> {
    None
  }

  fn source_location(&self) -> Option<&'static panic::Location<'static>> {
    None
  }

  fn request_layout(
    &mut self,
    _id: Option<&GlobalElementId>,
    _inspector_id: Option<&InspectorElementId>,
    window: &mut Window,
    cx: &mut App,
  ) -> (LayoutId, ()) {
    let mut style = Style::default();
    style.size.width = relative(1.).into();
    style.size.height = relative(1.).into();
    let layout_id = window.request_layout(style, [], cx);
    (layout_id, ())
  }

  fn prepaint(
    &mut self,
    _id: Option<&GlobalElementId>,
    _inspector_id: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    _request_layout: &mut (),
    window: &mut Window,
    _cx: &mut App,
  ) -> GridLayout {
    // Measurement font: single deterministic family with NO fallbacks. The
    // shaper would otherwise swap to a different fallback per glyph, and the
    // measured advance would no longer match the per-cell paint advance.
    // Pattern lifted from superhq-ai/superhq's `gpui-terminal` crate
    // (`crates/gpui-terminal/src/render.rs:262-293`).
    let measure_font = Font {
      family: self.font_family.clone(),
      features: FontFeatures::default(),
      fallbacks: None,
      weight: FontWeight::NORMAL,
      style: FontStyle::Normal,
    };
    let probe_run = TextRun {
      len: "│".len(),
      font: measure_font,
      color: hsla(0.0, 0.0, 0.5, 1.0),
      background_color: None,
      underline: None,
      strikethrough: None,
    };
    let probe = window
      .text_system()
      .shape_line(SharedString::from("│"), self.font_size, &[probe_run], None);
    let cell_width = probe.width;
    let line_height = (probe.ascent + probe.descent).ceil() * self.line_height_factor;

    let size_in_cells = grid_size(bounds.size, cell_width, line_height);
    if let (Some(on_resize), Some((cols, rows))) = (&self.on_resize, size_in_cells) {
      let shown = (
        self.content.lines.first().map_or(0, |l| l.cells.len()),
        self.content.lines.len(),
      );
      if shown != (usize::from(cols), usize::from(rows)) {
        on_resize(cols, rows);
      }
    }

    // Snap origin to device pixels so the grid doesn't shimmer when the
    // window is dragged between subpixel positions.
    let scale = window.scale_factor();
    let origin = Point::new(
      px((f32::from(bounds.origin.x) * scale).floor() / scale),
      px((f32::from(bounds.origin.y) * scale).floor() / scale),
    );

    *self.metrics_sink.lock() = size_in_cells.map(|(cols, _)| GridMetrics {
      origin,
      cell_width,
      line_height,
      cols: usize::from(cols),
      rows: self.content.lines.len(),
    });

    let bg_default = self.default_bg;
    let fg_default = self.default_fg;
    let mut bg_runs: Vec<BgRun> = Vec::new();
    let mut text_runs: Vec<TextRunSpec> = Vec::new();
    let mut cursor_overlay: Option<CursorOverlay> = None;

    for (row_idx, line) in self.content.lines.iter().enumerate() {
      let row_y = origin.y + line_height * row_idx;
      let cursor_in_row = self.cursor_visible && row_idx == self.content.cursor_row;
      let cursor_col = self.content.cursor_col;

      // ----- Background pass: merge same-color neighbors. -----
      let mut bg_run: Option<(usize, usize, Hsla)> = None; // (start, end, color)
      for (col, cell) in line.cells.iter().enumerate() {
        let mut bg = cell.bg.map_or(bg_default, rgb_to_hsla);
        // Cursor block paints the cursor cell with the cursor color so the
        // glyph below stays readable. Apply on the bg pass only.
        if cursor_in_row && col == cursor_col && matches!(self.cursor_style, TerminalCursorStyle::Block) {
          bg = self.cursor_color;
        }
        let drop = colors_match(bg, bg_default) && !(cursor_in_row && col == cursor_col);

        match (&mut bg_run, drop) {
          (Some(_), true) => {
            let (start, end, color) = bg_run.take().unwrap();
            bg_runs.push(make_bg(origin, row_y, start, end, color, cell_width, line_height));
          }
          (Some((_, end, color)), false) if colors_match(*color, bg) && *end + 1 == col => {
            *end = col;
          }
          (Some(_), false) => {
            let (start, end, color) = bg_run.take().unwrap();
            bg_runs.push(make_bg(origin, row_y, start, end, color, cell_width, line_height));
            bg_run = Some((col, col, bg));
          }
          (None, true) => {}
          (None, false) => {
            bg_run = Some((col, col, bg));
          }
        }
      }
      if let Some((start, end, color)) = bg_run.take() {
        bg_runs.push(make_bg(origin, row_y, start, end, color, cell_width, line_height));
      }

      // ----- Text pass: ONE shape_line per cell, painted at an explicit
      // x = origin.x + cell_width * col. Following superhq-ai/superhq's
      // gpui-terminal pattern (`crates/gpui-terminal/src/render.rs:686-754`).
      // Per-cell painting trades batch perf for pixel-exact column placement
      // — `force_width` snapping in shape_line drifts under sub-pixel
      // mismatches and produces phantom letter-spacing.
      for (col, cell) in line.cells.iter().enumerate() {
        if cell.char == '\0' || cell.char == ' ' {
          continue;
        }

        let is_block_cursor =
          cursor_in_row && col == cursor_col && matches!(self.cursor_style, TerminalCursorStyle::Block);

        let mut fg = cell.fg.map_or(fg_default, rgb_to_hsla);
        if cell.dim {
          fg = fg.opacity(0.65);
        }
        if is_block_cursor {
          fg = bg_default;
        }
        let attrs = CellAttrs {
          fg,
          bold: cell.bold,
          italic: cell.italic,
          underline: cell.underline,
          strikethrough: cell.strikethrough,
        };

        let mut buf = [0u8; 4];
        let ch_str: &str = match &cell.cluster {
          Some(cluster) => cluster,
          None => cell.char.encode_utf8(&mut buf),
        };
        text_runs.push(make_text_run(
          origin,
          row_y,
          col,
          ch_str,
          &attrs,
          cell_width,
          &self.font_family,
        ));
      }

      // ----- Cursor overlay (Bar / Underline). Block was painted inline. -----
      if cursor_in_row && !matches!(self.cursor_style, TerminalCursorStyle::Block) {
        let cx_px = origin.x + cell_width * cursor_col;
        let cell_bounds = Bounds::new(Point::new(cx_px, row_y), Size::new(cell_width, line_height));
        cursor_overlay = Some(CursorOverlay {
          bounds: cell_bounds,
          kind: self.cursor_style,
          color: self.cursor_color,
        });
      }
    }

    let span_rects = |spans: &[RowSpan]| -> Vec<Bounds<Pixels>> {
      spans
        .iter()
        .map(|span| {
          let y = origin.y + line_height * span.row;
          make_bg(origin, y, span.start, span.end, fg_default, cell_width, line_height).bounds
        })
        .collect()
    };
    let selection_rects = span_rects(&self.selection);
    let search_rects = span_rects(&self.search_matches);

    GridLayout {
      line_height,
      bounds,
      bg_runs,
      text_runs,
      cursor_overlay,
      selection_rects,
      selection_color: self.selection_color,
      search_rects,
      search_color: self.search_match_color,
      current_rects: span_rects(&self.current_match),
      link_rect: self
        .link
        .as_ref()
        .and_then(|link| span_rects(std::slice::from_ref(link)).pop()),
    }
  }

  fn paint(
    &mut self,
    _id: Option<&GlobalElementId>,
    _inspector_id: Option<&InspectorElementId>,
    _bounds: Bounds<Pixels>,
    _request_layout: &mut (),
    layout: &mut GridLayout,
    window: &mut Window,
    cx: &mut App,
  ) {
    // 1. Whole-grid background.
    window.paint_quad(fill(layout.bounds, self.default_bg));

    // 2. Per-run background quads.
    for bg in &layout.bg_runs {
      window.paint_quad(fill(bg.bounds, bg.color));
    }

    // Highlights go under the text, or it would lose its contrast.
    for rect in &layout.search_rects {
      window.paint_quad(fill(*rect, layout.search_color));
    }
    for rect in &layout.current_rects {
      window.paint_quad(fill(*rect, self.current_match_color));
    }
    for rect in &layout.selection_rects {
      window.paint_quad(fill(*rect, layout.selection_color));
    }

    // 3. One shaped glyph per cell. `force_width = None` so the shaper
    //    reports natural advance; the column origin already places each
    //    glyph at `origin.x + cell_width * col`.
    for tr in &layout.text_runs {
      let shaped =
        window
          .text_system()
          .shape_line(tr.text.clone(), self.font_size, std::slice::from_ref(&tr.run), None);
      let _ = shaped.paint(tr.origin, layout.line_height, TextAlign::Left, None, window, cx);
    }

    if let Some(rect) = layout.link_rect {
      let line = Bounds::new(
        Point::new(rect.origin.x, rect.origin.y + rect.size.height - px(2.)),
        Size::new(rect.size.width, px(1.)),
      );
      window.paint_quad(fill(line, self.cursor_color));
    }

    // 4. Cursor overlay (Bar / Underline). Block already painted inline.
    if let Some(cur) = &layout.cursor_overlay {
      let bounds = match cur.kind {
        TerminalCursorStyle::Block => cur.bounds,
        TerminalCursorStyle::Underline => {
          let stripe = px(2.0);
          Bounds::new(
            Point::new(
              cur.bounds.origin.x,
              cur.bounds.origin.y + cur.bounds.size.height - stripe,
            ),
            Size::new(cur.bounds.size.width, stripe),
          )
        }
        // Thin I-beam — 1px wide for a true beam look (not a thick stripe).
        TerminalCursorStyle::Bar => Bounds::new(cur.bounds.origin, Size::new(px(1.0), cur.bounds.size.height)),
      };
      window.paint_quad(fill(bounds, cur.color));
    }
  }
}

#[allow(clippy::too_many_arguments)]
fn make_bg(
  origin: Point<Pixels>,
  row_y: Pixels,
  start_col: usize,
  end_col: usize,
  color: Hsla,
  cell_width: Pixels,
  line_height: Pixels,
) -> BgRun {
  let x = f32::from(origin.x + cell_width * start_col);
  let w = f32::from(cell_width * (end_col - start_col + 1));
  // floor() left, ceil() width — adjacent same-color rects tile with no seam.
  let bounds = Bounds::new(point(px(x.floor()), row_y), size(px(w.ceil()), line_height));
  BgRun { bounds, color }
}

fn make_text_run(
  origin: Point<Pixels>,
  row_y: Pixels,
  start_col: usize,
  text: &str,
  attrs: &CellAttrs,
  cell_width: Pixels,
  family: &SharedString,
) -> TextRunSpec {
  let x = origin.x + cell_width * start_col;
  let weight = if attrs.bold {
    FontWeight::BOLD
  } else {
    FontWeight::NORMAL
  };
  let style = if attrs.italic {
    FontStyle::Italic
  } else {
    FontStyle::Normal
  };
  let underline = if attrs.underline {
    Some(gpui_kit::UnderlineStyle {
      color: Some(attrs.fg),
      thickness: px(1.0),
      wavy: false,
    })
  } else {
    None
  };
  let strikethrough = if attrs.strikethrough {
    Some(gpui_kit::StrikethroughStyle {
      color: Some(attrs.fg),
      thickness: px(1.0),
    })
  } else {
    None
  };
  let run = TextRun {
    len: text.len(),
    font: monospace_font(family, weight, style),
    color: attrs.fg,
    background_color: None,
    underline,
    strikethrough,
  };
  TextRunSpec {
    origin: Point::new(x, row_y),
    text: SharedString::from(text.to_string()),
    run,
  }
}

/// Build a `Font` for terminal cells. Single family, no fallbacks — a
/// fallback chain causes per-glyph font swaps in the shaper, which makes
/// natural advance widths drift between cells and produces visible
/// letter-spacing in the grid.
fn monospace_font(family: &SharedString, weight: FontWeight, style: FontStyle) -> Font {
  Font {
    family: family.clone(),
    features: FontFeatures::default(),
    weight,
    style,
    fallbacks: None,
  }
}

fn rgb_to_hsla((r, g, b): (u8, u8, u8)) -> Hsla {
  Rgba {
    r: f32::from(r) / 255.0,
    g: f32::from(g) / 255.0,
    b: f32::from(b) / 255.0,
    a: 1.0,
  }
  .into()
}

/// Whole cells that fit in `available`, as `(columns, rows)`. `None` while the
/// font has no measurable size.
fn grid_size(available: Size<Pixels>, cell_width: Pixels, line_height: Pixels) -> Option<(u16, u16)> {
  if cell_width <= px(0.) || line_height <= px(0.) {
    return None;
  }
  Some((
    clamp_cells(available.width / cell_width, 20.0),
    clamp_cells(available.height / line_height, 5.0),
  ))
}

#[allow(
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  reason = "clamped to 5..=1000 before the cast"
)]
fn clamp_cells(cells: f32, min: f32) -> u16 {
  cells.floor().clamp(min, 1000.0) as u16
}

fn colors_match(a: Hsla, b: Hsla) -> bool {
  let eps = 1e-3_f32;
  (a.h - b.h).abs() < eps && (a.s - b.s).abs() < eps && (a.l - b.l).abs() < eps && (a.a - b.a).abs() < eps
}
