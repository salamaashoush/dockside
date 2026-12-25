//! The terminal view: draws a [`TerminalSource`] and routes keyboard, mouse,
//! clipboard and search input to it.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::{
  ActiveTheme, Sizable,
  button::{Button, ButtonVariants},
  h_flex,
  input::{Input, InputEvent, InputState},
  v_flex,
};
use gpui_kit::{
  App, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, KeyDownEvent,
  MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, ScrollDelta, ScrollEvent, Subscription, Task,
  Window, div, prelude::*, px, relative,
};
use parking_lot::Mutex;

use super::grid_element::{GridMetrics, TerminalGrid};
use super::selection::{GridCell, Selection, find_matches};
use super::{KeyInput, LogStream, PtyTerminal, TerminalContent, TerminalSessionType, TerminalSource};
use crate::state::settings_state;

const CURSOR_BLINK: Duration = Duration::from_millis(530);
/// Pause between redraws while output is streaming.
const FRAME: Duration = Duration::from_millis(16);
const DRAG_SCROLL: Duration = Duration::from_millis(33);

struct Search {
  input: Entity<InputState>,
  _changed: Subscription,
}

pub struct TerminalView {
  source: Option<Arc<dyn TerminalSource>>,
  /// What to start again on reconnect; `None` for log streams.
  session: Option<TerminalSessionType>,
  /// The session could not be started at all.
  start_error: Option<String>,
  focus_handle: FocusHandle,
  cursor_on: bool,
  selection: Option<Selection>,
  search: Option<Search>,
  metrics: Arc<Mutex<Option<GridMetrics>>>,
  /// Wheel movement too small to have scrolled a whole row yet.
  pending_scroll: f32,
  drag_position: Point<Pixels>,
  redraw: Task<()>,
  drag_scroll: Task<()>,
  _blink: Task<()>,
  _settings: Subscription,
}

impl TerminalView {
  pub fn new(session: TerminalSessionType, cx: &mut Context<'_, Self>) -> Self {
    let mut view = Self::build(cx);
    view.session = Some(session);
    view.connect(cx);
    view
  }

  pub fn for_colima(profile: Option<String>, cx: &mut Context<'_, Self>) -> Self {
    Self::new(TerminalSessionType::colima_ssh(profile), cx)
  }

  /// Show a log stream: same grid, selection and search, no input.
  pub fn for_log_stream(stream: Arc<LogStream>, cx: &mut Context<'_, Self>) -> Self {
    let mut view = Self::build(cx);
    view.attach(stream, cx);
    view
  }

  fn build(cx: &mut Context<'_, Self>) -> Self {
    Self {
      source: None,
      session: None,
      start_error: None,
      focus_handle: cx.focus_handle().tab_stop(true),
      cursor_on: true,
      selection: None,
      search: None,
      metrics: Arc::default(),
      pending_scroll: 0.0,
      drag_position: Point::default(),
      redraw: Task::ready(()),
      drag_scroll: Task::ready(()),
      _blink: Self::blink(cx),
      _settings: cx.observe(&settings_state(cx), |_, _, cx| cx.notify()),
    }
  }

  fn connect(&mut self, cx: &mut Context<'_, Self>) {
    let Some(session) = &self.session else { return };
    self.selection = None;
    match PtyTerminal::new(session) {
      Ok(terminal) => self.attach(Arc::new(terminal), cx),
      Err(err) => {
        self.source = None;
        self.start_error = Some(err.to_string());
      }
    }
    cx.notify();
  }

  /// Display `source`, redrawing only when it publishes something new.
  fn attach(&mut self, source: Arc<dyn TerminalSource>, cx: &mut Context<'_, Self>) {
    let shared = Arc::clone(source.shared());
    self.source = Some(source);
    self.start_error = None;
    self.redraw = cx.spawn(async move |this, cx| {
      loop {
        shared.changed().await;
        if this.update(cx, |_, cx| cx.notify()).is_err() || shared.is_closed() {
          break;
        }
        cx.background_executor().timer(FRAME).await;
      }
    });
  }

  fn blink(cx: &mut Context<'_, Self>) -> Task<()> {
    cx.spawn(async move |this, cx| {
      loop {
        cx.background_executor().timer(CURSOR_BLINK).await;
        let updated = this.update(cx, |this, cx| {
          let blinks = this.session.is_some() && settings_state(cx).read(cx).settings.terminal_cursor_blink;
          let cursor_on = !(blinks && this.cursor_on);
          if cursor_on != this.cursor_on {
            this.cursor_on = cursor_on;
            cx.notify();
          }
        });
        if updated.is_err() {
          break;
        }
      }
    })
  }

  fn content(&self) -> Arc<TerminalContent> {
    self
      .source
      .as_ref()
      .map(|source| source.shared().content())
      .unwrap_or_default()
  }

  fn paste(&self, cx: &mut Context<'_, Self>) {
    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
      && let Some(source) = &self.source
    {
      source.paste(text);
      source.scroll_to_bottom();
    }
  }

  fn copy_selection(&self, cx: &mut Context<'_, Self>) {
    if let Some(selection) = self.selection.as_ref().filter(|s| !s.is_empty()) {
      cx.write_to_clipboard(ClipboardItem::new_string(selection.text()));
    }
  }

  fn open_search(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in visible output"));
    input.update(cx, |input, cx| input.focus(window, cx));
    self.search = Some(Search {
      _changed: cx.subscribe(&input, |_, _, event, cx| {
        if matches!(event, InputEvent::Change) {
          cx.notify();
        }
      }),
      input,
    });
    cx.notify();
  }

  pub fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    if self.search.is_some() {
      self.close_search(window, cx);
    } else {
      self.open_search(window, cx);
    }
  }

  fn close_search(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.search = None;
    self.focus_handle.focus(window, cx);
    cx.notify();
  }

  fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
    let keystroke = &event.keystroke;
    let mods = keystroke.modifiers;
    let key = keystroke.key.as_str();

    // Plain Ctrl+letter belongs to the program, so outside macOS the view's
    // own shortcuts also need Shift.
    let shortcut = if cfg!(target_os = "macos") {
      mods.platform && !mods.control && !mods.alt
    } else {
      mods.control && mods.shift && !mods.alt
    };

    if shortcut && key.eq_ignore_ascii_case("f") {
      self.toggle_search(window, cx);
      cx.stop_propagation();
      return;
    }
    if !self.focus_handle.is_focused(window) {
      if key == "escape" && self.search.is_some() {
        self.close_search(window, cx);
        cx.stop_propagation();
      }
      return;
    }
    if shortcut {
      match key.to_ascii_lowercase().as_str() {
        "c" => self.copy_selection(cx),
        "v" => self.paste(cx),
        _ => return,
      }
      cx.stop_propagation();
      return;
    }
    if mods.platform || self.session.is_none() {
      return;
    }

    let Some(source) = &self.source else { return };
    source.scroll_to_bottom();
    source.send_key(KeyInput {
      key: keystroke.key.clone(),
      text: keystroke.key_char.clone(),
      ctrl: mods.control,
      alt: mods.alt,
      shift: mods.shift,
    });
    self.selection = None;
    self.cursor_on = true;
    cx.stop_propagation();
    cx.notify();
  }

  fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<'_, Self>) {
    let Some(line_height) = self.metrics.lock().map(|m| m.line_height) else {
      return;
    };
    self.pending_scroll += match event.delta {
      ScrollDelta::Lines(delta) => delta.y,
      ScrollDelta::Pixels(delta) => delta.y / line_height,
    };
    let rows = self.pending_scroll.trunc();
    if rows == 0.0 {
      return;
    }
    self.pending_scroll -= rows;
    if let Some(source) = &self.source {
      #[allow(clippy::cast_possible_truncation, reason = "a wheel event moves a handful of rows")]
      source.scroll_by(-(rows as isize));
    }
    cx.stop_propagation();
  }

  /// The cell under `position`, clamped to the grid.
  fn cell_at(&self, position: Point<Pixels>) -> Option<GridCell> {
    let metrics = (*self.metrics.lock())?;
    let row = cell_index((position.y - metrics.origin.y) / metrics.line_height, metrics.rows)?;
    Some(GridCell {
      col: cell_index((position.x - metrics.origin.x) / metrics.cell_width, metrics.cols)?,
      row: self.content().top_row + row,
    })
  }

  fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.focus_handle.focus(window, cx);
    let Some(cell) = self.cell_at(event.position) else {
      return;
    };
    let content = self.content();
    self.selection = match (event.click_count, self.selection.take()) {
      (1, Some(mut selection)) if event.modifiers.shift => {
        selection.extend_to(cell);
        selection.dragging = true;
        Some(selection)
      }
      (2, _) => Selection::word_at(&content, cell),
      (3, _) => Selection::line_at(&content, cell),
      _ => Some(Selection::drag_from(cell)),
    };
    self.drag_position = event.position;
    if self.is_dragging() {
      self.drag_scroll = Self::scroll_while_dragging(cx);
    }
    cx.notify();
  }

  fn is_dragging(&self) -> bool {
    self.selection.as_ref().is_some_and(|s| s.dragging)
  }

  fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<'_, Self>) {
    self.drag_position = position;
    if let Some(cell) = self.cell_at(position)
      && let Some(selection) = &mut self.selection
    {
      selection.extend_to(cell);
      cx.notify();
    }
  }

  fn end_drag(&mut self, cx: &mut Context<'_, Self>) {
    if let Some(selection) = &mut self.selection {
      selection.dragging = false;
      if selection.is_empty() {
        self.selection = None;
      }
      cx.notify();
    }
  }

  /// Keep scrolling while a drag is held above or below the grid.
  fn scroll_while_dragging(cx: &mut Context<'_, Self>) -> Task<()> {
    cx.spawn(async move |this, cx| {
      loop {
        cx.background_executor().timer(DRAG_SCROLL).await;
        let dragging = this.update(cx, |this, cx| {
          let metrics = *this.metrics.lock();
          if let (Some(metrics), Some(source)) = (metrics, &this.source) {
            let y = this.drag_position.y - metrics.origin.y;
            if y < px(0.) {
              source.scroll_by(-1);
            } else if y >= metrics.line_height * metrics.rows {
              source.scroll_by(1);
            }
            this.drag_to(this.drag_position, cx);
          }
          this.is_dragging()
        });
        if !dragging.unwrap_or(false) {
          break;
        }
      }
    })
  }

  fn render_error(err: &str, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let (headline, hint) = classify_terminal_error(err);
    let theme = cx.theme();
    v_flex()
      .size_full()
      .items_center()
      .justify_center()
      .gap_3()
      .p_6()
      .text_center()
      .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(headline))
      .child(
        div()
          .max_w_128()
          .text_sm()
          .text_color(theme.muted_foreground)
          .child(hint),
      )
      .child(
        div()
          .max_w_128()
          .text_xs()
          .font_family(theme.mono_font_family.clone())
          .text_color(theme.muted_foreground)
          .child(err.to_string()),
      )
      .child(Self::reconnect_button("Try again", cx))
  }

  fn reconnect_button(label: &'static str, cx: &mut Context<'_, Self>) -> Button {
    Button::new("terminal-reconnect")
      .label(label)
      .small()
      .outline()
      .on_click(cx.listener(|this, _, _, cx| this.connect(cx)))
  }

  fn render_ended(cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    h_flex()
      .flex_shrink_0()
      .justify_between()
      .pt_2()
      .child(
        div()
          .text_sm()
          .text_color(cx.theme().muted_foreground)
          .child("Session ended"),
      )
      .child(Self::reconnect_button("Reconnect", cx))
  }

  fn render_search(input: &Entity<InputState>, matches: usize, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    h_flex()
      .flex_shrink_0()
      .gap_2()
      .pb_2()
      .child(div().flex_1().child(Input::new(input).small()))
      .child(
        div()
          .text_xs()
          .text_color(cx.theme().muted_foreground)
          .child(match matches {
            1 => "1 match".to_string(),
            n => format!("{n} matches"),
          }),
      )
      .child(
        Button::new("terminal-search-close")
          .label("Done")
          .small()
          .ghost()
          .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx))),
      )
  }

  fn render_scrollbar(content: &TerminalContent, cx: &App) -> Option<impl IntoElement + use<>> {
    let visible = content.lines.len();
    if content.total_rows <= visible {
      return None;
    }
    let height = fraction(visible, content.total_rows).max(0.04);
    let progress = fraction(content.top_row, content.total_rows - visible);
    Some(
      div()
        .absolute()
        .right_0()
        .w_1()
        .top(relative(progress * (1.0 - height)))
        .h(relative(height))
        .rounded(cx.theme().radius_full())
        .bg(cx.theme().scrollbar_thumb),
    )
  }
}

impl Focusable for TerminalView {
  fn focus_handle(&self, _cx: &App) -> FocusHandle {
    self.focus_handle.clone()
  }
}

impl Render for TerminalView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let settings = settings_state(cx).read(cx).settings.clone();
    let error = self
      .start_error
      .clone()
      .or_else(|| self.source.as_ref().and_then(|s| s.shared().error()));
    let ended = self.session.is_some() && self.source.as_ref().is_some_and(|s| s.shared().is_closed());

    let content = self.content();
    if let Some(selection) = &mut self.selection {
      selection.capture(&content);
    }
    let search_matches = self
      .search
      .as_ref()
      .map(|search| find_matches(&content, &search.input.read(cx).value()))
      .unwrap_or_default();
    let match_count = search_matches.len();

    let theme = cx.theme();
    let background = theme.sidebar;
    let radius = theme.radius;
    let font_family = crate::ui::theme::terminal_font(&settings.terminal_font_family, cx);
    let grid = TerminalGrid {
      cursor_visible: content.cursor_visible && self.cursor_on && !ended && self.session.is_some(),
      font_family,
      font_size: px(settings.terminal_font_size),
      line_height_factor: settings.terminal_line_height,
      default_fg: theme.foreground,
      default_bg: background,
      cursor_color: theme.link,
      cursor_style: settings.terminal_cursor_style,
      on_resize: self.source.as_ref().map(|s| s.resize_callback()),
      selection: self
        .selection
        .as_ref()
        .map(|s| s.visible_spans(&content))
        .unwrap_or_default(),
      selection_color: overlay(theme.selection),
      search_matches,
      search_match_color: overlay(theme.warning),
      metrics_sink: Arc::clone(&self.metrics),
      content: Arc::clone(&content),
    };

    let root = v_flex()
      .id("terminal")
      .key_context("Terminal")
      .track_focus(&self.focus_handle)
      .size_full()
      .min_h_0()
      .p_3()
      .bg(background)
      .rounded(radius);
    if let Some(err) = error {
      return root.child(Self::render_error(&err, cx));
    }

    let search_bar = self
      .search
      .as_ref()
      .map(|search| Self::render_search(&search.input.clone(), match_count, cx));
    root
      .on_key_down(cx.listener(Self::on_key_down))
      .on_scroll(cx.listener(|this, event, _, cx| this.on_scroll(event, cx)))
      .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
        if event.dragging() && this.is_dragging() {
          this.drag_to(event.position, cx);
        }
      }))
      .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
      .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
      .children(search_bar)
      .child(
        div()
          .id("terminal-grid")
          .relative()
          .flex_1()
          .min_h_0()
          .w_full()
          .overflow_hidden()
          .cursor_text()
          .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
          .child(grid)
          .children(Self::render_scrollbar(&content, cx)),
      )
      .when(ended, |el| el.child(Self::render_ended(cx)))
  }
}

/// Keep text under a highlight readable whatever alpha the theme chose.
fn overlay(color: Hsla) -> Hsla {
  color.alpha(color.a.min(0.35))
}

fn cell_index(position: f32, count: usize) -> Option<usize> {
  let last = u16::try_from(count.checked_sub(1)?).unwrap_or(u16::MAX);
  #[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=last before the cast"
  )]
  Some(position.clamp(0.0, f32::from(last)) as usize)
}

#[allow(clippy::cast_precision_loss, reason = "drives a scrollbar a few hundred pixels tall")]
fn fraction(part: usize, whole: usize) -> f32 {
  part as f32 / whole as f32
}

/// Classify a raw terminal error into (headline, hint) for the user.
fn classify_terminal_error(err: &str) -> (&'static str, &'static str) {
  let lower = err.to_lowercase();
  if lower.contains("no such container") || lower.contains("container not found") || lower.contains("no longer exists")
  {
    return (
      "Container not found",
      "It may have been removed. Refresh the container list and try again.",
    );
  }
  if lower.contains("is not running") || lower.contains("has exited") || lower.contains("exited") {
    return ("Container is not running", "Start the container first, then reconnect.");
  }
  if lower.contains("is paused") {
    return (
      "Container is paused",
      "Unpause the container to open a terminal session.",
    );
  }
  if lower.contains("oci runtime exec failed")
    || lower.contains("executable file not found")
    || lower.contains("no such file or directory")
  {
    return (
      "No shell available in this container",
      "Minimal images (distroless, scratch) ship without /bin/sh. Use `docker run --rm -it your-image sh` on a debug variant instead.",
    );
  }
  if lower.contains("permission denied") {
    return (
      "Permission denied",
      "The container or Docker daemon refused the exec. You may need elevated privileges.",
    );
  }
  if lower.contains("not supported on this platform") {
    return (
      "Terminal not supported on this platform",
      "Terminal sessions currently work on macOS and Linux only.",
    );
  }
  (
    "Failed to attach terminal",
    "Inspect the error below for details, then try Reconnect.",
  )
}
