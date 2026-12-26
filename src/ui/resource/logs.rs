//! A log: colored, filtered and selectable however long it is.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dockside_core::logs::{AnsiColor, Level, LogChunk, LogLine, LogReader, Mark};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{
  ActiveTheme, ElementExt, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  AnyElement, App, ClipboardItem, Context, Div, Entity, FocusHandle, FollowMode, FontStyle, FontWeight, HighlightStyle,
  Hsla, KeyDownEvent, ListAlignment, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render,
  Rgba, SharedString, StyledText, Subscription, Task, TextLayout, UnderlineStyle, Window, combine_highlights, div,
  list, prelude::*, px, rems,
};
use tokio::sync::mpsc::Sender;

use super::info::code_block;
use super::panes::{pane_toolbar, source_picker};
use super::{Pane, message};
use crate::assets::AppIcon;
use crate::keybindings::FocusSearch;
use crate::services;
use crate::state::settings_state;
use crate::ui::theme::readable;

/// Older lines are forgotten.
const KEPT: usize = 50_000;
/// How long the pasts of several writers may take to arrive. They come one
/// after the other, but are read as one.
const GATHERING: Duration = Duration::from_secs(3);
/// Pause between redraws while lines stream in.
const FRAME: Duration = Duration::from_millis(33);

/// What a [`LogsPane`] asks its source for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogRequest {
  /// Container name, when the resource has several.
  pub source: Option<SharedString>,
  /// The run before the last restart.
  pub previous: bool,
}

/// Starts writing logs into the channel. Dropping the task stops it.
pub type StartLogs = Rc<dyn Fn(LogRequest, Sender<LogChunk>, &mut App) -> Task<anyhow::Result<()>>>;

/// A character in a line. Lines are counted from the first ever read.
type Place = (u64, usize);

struct Selection {
  anchor: Place,
  head: Place,
  is_dragged: bool,
}

impl Selection {
  fn ends(&self) -> (Place, Place) {
    (self.anchor.min(self.head), self.anchor.max(self.head))
  }

  /// The part of a line of `len` bytes that is selected.
  fn within(&self, id: u64, len: usize) -> Range<usize> {
    let (start, end) = self.ends();
    if id < start.0 || id > end.0 {
      return 0..0;
    }
    let from = if id == start.0 { start.1.min(len) } else { 0 };
    let to = if id == end.0 { end.1.min(len) } else { len };
    from..to
  }
}

/// Which lines to show.
#[derive(Default)]
struct Filter {
  /// In lower case.
  text: String,
  level: Option<Level>,
  /// Only what these wrote. Everyone's when empty.
  writers: HashSet<Arc<str>>,
}

impl Filter {
  fn matches(&self, line: &LogLine) -> bool {
    let is_wanted = |writer: &Arc<str>| self.writers.contains(writer);
    self.level.is_none_or(|level| line.level >= Some(level))
      && (self.writers.is_empty() || line.source.as_ref().is_some_and(is_wanted))
      && (self.text.is_empty() || !find(&line.text, &self.text).is_empty() || !find(&line.raw, &self.text).is_empty())
  }
}

/// Where `text` contains `wanted`, which is in lower case.
fn find(text: &str, wanted: &str) -> Vec<Range<usize>> {
  if wanted.is_empty() {
    return Vec::new();
  }
  let mut found = Vec::new();
  let mut at = 0;
  while at < text.len() {
    let mut rest = text[at..].char_indices();
    let mut letters = wanted.chars();
    let mut end = at;
    let is_match = loop {
      let Some(letter) = letters.next() else {
        break true;
      };
      match rest.next() {
        Some((offset, c)) if c == letter || c.to_lowercase().eq([letter]) => end = at + offset + c.len_utf8(),
        _ => break false,
      }
    };
    if is_match {
      found.push(at..end);
      at = end;
    } else {
      at += text[at..].chars().next().map_or(1, char::len_utf8);
    }
  }
  found
}

/// The word around `at`.
fn word_at(text: &str, at: usize) -> Range<usize> {
  let is_word = |c: char| c.is_alphanumeric() || "_-./".contains(c);
  let start = text[..at].rfind(|c| !is_word(c));
  let start = start.map_or(0, |start| {
    start + text[start..].chars().next().map_or(1, char::len_utf8)
  });
  let end = text[at..].find(|c| !is_word(c)).map_or(text.len(), |end| at + end);
  start..end.max(start)
}

pub struct LogsPane {
  sources: Vec<SharedString>,
  selected: usize,
  request: LogRequest,
  has_previous: bool,
  start: StartLogs,

  lines: VecDeque<Rc<LogLine>>,
  started: Instant,
  /// Of the first line that is kept.
  first: u64,
  /// Of the lines that are shown.
  shown: VecDeque<u64>,
  /// Of the lines whose fields are laid out.
  unfolded: HashSet<u64>,
  list: ListState,
  /// Lines that arrived below what is in view.
  unseen: usize,
  /// Everyone who wrote, in the order they first did.
  writers: Vec<Arc<str>>,

  filter: Filter,
  input: Entity<InputState>,
  has_times: bool,
  wraps: bool,

  selection: Option<Selection>,
  /// Text that is on the screen, by line.
  layouts: Rc<RefCell<HashMap<u64, TextLayout>>>,
  pointer: Point<Pixels>,
  focus: FocusHandle,

  /// Why there is no more to come.
  ending: Option<SharedString>,
  reading: Task<()>,
  scrolling: Task<()>,
  _input: Subscription,
}

impl LogsPane {
  /// `sources` are the containers to choose from; `has_previous` offers the
  /// logs of the run before the last restart.
  pub fn open(
    sources: Vec<SharedString>,
    has_previous: bool,
    start: StartLogs,
    window: &mut Window,
    cx: &mut App,
  ) -> Pane {
    let pane = cx.new(|cx| {
      let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter lines"));
      let on_input = cx.subscribe(&input, |this: &mut Self, input, event, cx| {
        if matches!(event, InputEvent::Change) {
          this.filter.text = input.read(cx).value().to_lowercase();
          this.show_matches(cx);
        }
      });
      let list = ListState::new(0, ListAlignment::Top, px(300.));
      list.set_follow_mode(FollowMode::Tail);
      let view = cx.weak_entity();
      list.set_scroll_handler(move |_, _, cx| {
        view.update(cx, |_, cx| cx.notify()).ok();
      });
      let mut pane = Self {
        request: LogRequest {
          source: sources.first().cloned(),
          previous: false,
        },
        sources,
        selected: 0,
        has_previous,
        start,
        lines: VecDeque::new(),
        started: Instant::now(),
        first: 0,
        shown: VecDeque::new(),
        unfolded: HashSet::new(),
        list,
        unseen: 0,
        writers: Vec::new(),
        filter: Filter::default(),
        input,
        has_times: settings_state(cx).read(cx).settings.log_timestamps,
        wraps: true,
        selection: None,
        layouts: Rc::default(),
        pointer: Point::default(),
        focus: cx.focus_handle().tab_stop(true),
        ending: None,
        reading: Task::ready(()),
        scrolling: Task::ready(()),
        _input: on_input,
      };
      pane.restart(cx);
      pane
    });
    let reopened = pane.clone();
    Pane::new(pane).on_started(move |cx| {
      reopened.update(cx, |this, cx| {
        if this.ending.is_some() && !this.request.previous {
          this.restart(cx);
        }
      });
    })
  }

  /// Read the log from its beginning.
  fn restart(&mut self, cx: &mut Context<'_, Self>) {
    self.clear(cx);
    self.writers.clear();
    self.filter.writers.clear();
    self.ending = None;
    self.started = Instant::now();
    let (sender, chunks) = tokio::sync::mpsc::channel(256);
    let writing = (self.start)(self.request.clone(), sender, cx);
    self.reading = cx.spawn(async move |this, cx| {
      let mut reader = LogReader::new(chunks);
      loop {
        let read = cx.background_executor().spawn(async move {
          let lines = reader.next().await;
          (reader, lines)
        });
        let (back, lines) = read.await;
        reader = back;
        if lines.is_empty() || this.update(cx, |this, cx| this.push(lines, cx)).is_err() {
          break;
        }
        cx.background_executor().timer(FRAME).await;
      }
      let ending = match writing.await {
        Ok(()) => "End of the log".to_string(),
        Err(err) => format!("{err:#}"),
      };
      this
        .update(cx, |this, cx| {
          this.ending = Some(ending.into());
          cx.notify();
        })
        .ok();
    });
    cx.notify();
  }

  fn push(&mut self, lines: Vec<LogLine>, cx: &mut Context<'_, Self>) {
    let last = self.lines.back().and_then(|line| line.at);
    let times = last.into_iter().chain(lines.iter().filter_map(|line| line.at));
    let is_mixed = !times.is_sorted() && self.started.elapsed() < GATHERING;
    let mut added = 0;
    for line in lines {
      if let Some(source) = line.source.as_ref().filter(|source| !self.writers.contains(source)) {
        self.writers.push(Arc::clone(source));
      }
      if self.filter.matches(&line) {
        self.shown.push_back(self.first + self.lines.len() as u64);
        added += 1;
      }
      self.lines.push_back(Rc::new(line));
    }
    let count = self.list.item_count();
    self.list.splice(count..count, added);
    if !self.list.is_following_tail() {
      self.unseen += added;
    }
    if is_mixed {
      self.lines.make_contiguous().sort_by_key(|line| line.at);
      self.show_matches(cx);
    }
    self.forget_old();
    cx.notify();
  }

  fn forget_old(&mut self) {
    let excess = self.lines.len().saturating_sub(KEPT);
    if excess == 0 {
      return;
    }
    self.lines.drain(..excess);
    self.first += excess as u64;
    let gone = self.shown.partition_point(|id| *id < self.first);
    self.shown.drain(..gone);
    self.list.splice(0..gone, 0);
    self.unfolded.retain(|id| *id >= self.first);
  }

  /// Empty the screen, and go on from here.
  fn clear(&mut self, cx: &mut Context<'_, Self>) {
    self.first += self.lines.len() as u64;
    self.lines.clear();
    self.unfolded.clear();
    self.show_matches(cx);
  }

  /// Show what passes the filter, from its end.
  fn show_matches(&mut self, cx: &mut Context<'_, Self>) {
    let ids = self.first..;
    let lines = ids.zip(&self.lines);
    self.shown = lines
      .filter(|(_, line)| self.filter.matches(line))
      .map(|(id, _)| id)
      .collect();
    self.selection = None;
    self.list.reset(self.shown.len());
    self.follow(cx);
  }

  fn follow(&mut self, cx: &mut Context<'_, Self>) {
    self.unseen = 0;
    self.list.set_follow_mode(FollowMode::Tail);
    cx.notify();
  }

  fn line(&self, id: u64) -> Option<&Rc<LogLine>> {
    self.lines.get(usize::try_from(id.checked_sub(self.first)?).ok()?)
  }

  /// The character at `position`, or the nearest one that is on the screen.
  fn place_at(&self, position: Point<Pixels>) -> Option<Place> {
    let layouts = self.layouts.borrow();
    let distance = |layout: &TextLayout| {
      let bounds = layout.bounds();
      (bounds.top() - position.y)
        .max(position.y - bounds.bottom())
        .max(px(0.))
    };
    let (id, layout) = layouts.iter().min_by(|a, b| {
      distance(a.1)
        .partial_cmp(&distance(b.1))
        .unwrap_or(std::cmp::Ordering::Equal)
    })?;
    let bounds = layout.bounds();
    let at = if position.y > bounds.bottom() {
      layout.len()
    } else {
      layout.index_for_position(position).unwrap_or_else(|nearest| nearest)
    };
    Some((*id, at.min(layout.len())))
  }

  fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.focus.focus(window, cx);
    let Some(place) = self.place_at(event.position) else {
      return;
    };
    let text = self
      .line(place.0)
      .map(|line| Arc::clone(&line.text))
      .unwrap_or_default();
    let anchor = match (&self.selection, event.modifiers.shift) {
      (Some(selection), true) => selection.anchor,
      _ => place,
    };
    let (anchor, head) = match event.click_count {
      1 => (anchor, place),
      2 => {
        let word = word_at(&text, place.1.min(text.len()));
        ((place.0, word.start), (place.0, word.end))
      }
      _ => ((place.0, 0), (place.0, text.len())),
    };
    self.pointer = event.position;
    self.selection = Some(Selection {
      anchor,
      head,
      is_dragged: event.click_count == 1,
    });
    self.scrolling = Self::scroll_while_dragged(cx);
    cx.notify();
  }

  fn drag(&mut self, position: Point<Pixels>, cx: &mut Context<'_, Self>) {
    self.pointer = position;
    let place = self.place_at(position);
    if let (Some(selection), Some(place)) = (&mut self.selection, place)
      && selection.is_dragged
      && selection.head != place
    {
      selection.head = place;
      cx.notify();
    }
  }

  /// End a drag, or open the link that was clicked.
  fn release(&mut self, cx: &mut Context<'_, Self>) {
    self.scrolling = Task::ready(());
    let Some(selection) = &mut self.selection else {
      return;
    };
    let was_dragged = std::mem::take(&mut selection.is_dragged);
    if !was_dragged || selection.anchor != selection.head {
      return;
    }
    let (id, at) = selection.anchor;
    self.selection = None;
    if let Some(line) = self.line(id) {
      let mut marks = line.marks.iter();
      if let Some((link, _)) = marks.find(|(range, mark)| *mark == Mark::Link && range.contains(&at)) {
        cx.open_url(&line.text[link.clone()]);
      }
    }
    cx.notify();
  }

  /// Keep scrolling while a drag is held above or below the lines.
  fn scroll_while_dragged(cx: &mut Context<'_, Self>) -> Task<()> {
    cx.spawn(async move |this, cx| {
      loop {
        cx.background_executor().timer(FRAME).await;
        let is_dragged = this.update(cx, |this, cx| {
          let bounds = this.list.viewport_bounds();
          let above = (bounds.top() - this.pointer.y).max(px(0.));
          let below = (this.pointer.y - bounds.bottom()).max(px(0.));
          if above > px(0.) || below > px(0.) {
            this.list.scroll_by((below - above).clamp(px(-40.), px(40.)));
            this.drag(this.pointer, cx);
            cx.notify();
          }
          this.selection.as_ref().is_some_and(|selection| selection.is_dragged)
        });
        if !is_dragged.unwrap_or(false) {
          break;
        }
      }
    })
  }

  fn selected_text(&self) -> Option<String> {
    let selection = self.selection.as_ref()?;
    let (start, end) = selection.ends();
    let from = self.shown.partition_point(|id| *id < start.0);
    let parts = self.shown.iter().skip(from).take_while(|id| **id <= end.0);
    let parts: Vec<&str> = parts
      .filter_map(|id| {
        let line = self.line(*id)?;
        Some(&line.text[selection.within(*id, line.text.len())])
      })
      .collect();
    let text = parts.join("\n");
    (!text.is_empty()).then_some(text)
  }

  fn select_all(&mut self, cx: &mut Context<'_, Self>) {
    if let (Some(first), Some(last)) = (self.shown.front(), self.shown.back()) {
      self.selection = Some(Selection {
        anchor: (*first, 0),
        head: (*last, usize::MAX),
        is_dragged: false,
      });
      cx.notify();
    }
  }

  fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
    let is_focused = self.focus.is_focused(window);
    let (key, mods) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
    let has_shortcut = mods.secondary(cx);
    let page = self.list.viewport_bounds().size.height;
    match key {
      "c" if has_shortcut && is_focused => {
        if let Some(text) = self.selected_text() {
          cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
      }
      "a" if has_shortcut && is_focused => self.select_all(cx),
      "escape" if self.selection.is_some() => self.selection = None,
      "escape" if !self.filter.text.is_empty() => {
        self.input.update(cx, |input, cx| input.set_value("", window, cx));
        self.filter.text.clear();
        self.show_matches(cx);
      }
      "up" if is_focused => self.list.scroll_by(px(-40.)),
      "down" if is_focused => self.list.scroll_by(px(40.)),
      "pageup" if is_focused => self.list.scroll_by(-page),
      "pagedown" if is_focused => self.list.scroll_by(page),
      "home" if is_focused => self.list.scroll_by(px(-1e9)),
      "end" if is_focused => self.follow(cx),
      _ => return,
    }
    cx.stop_propagation();
    cx.notify();
  }

  /// Ask where to, and write all lines there as they came.
  fn save(&self, cx: &mut Context<'_, Self>) {
    let lines: Vec<_> = self
      .lines
      .iter()
      .map(|line| (line.at, line.source.clone(), Arc::clone(&line.raw)))
      .collect();
    let folder = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&folder, Some("log.txt"));
    cx.spawn(async move |_, cx| {
      let Ok(Ok(Some(path))) = chosen.await else {
        return;
      };
      let name = path.display().to_string();
      let written = cx.background_executor().spawn(async move {
        let mut text = String::new();
        for (at, source, line) in lines {
          let before = [at.map(|at| at.to_string()), source.map(|source| source.to_string())];
          for part in before.into_iter().flatten() {
            text.push_str(&part);
            text.push(' ');
          }
          text.push_str(&line);
          text.push('\n');
        }
        std::fs::write(path, text)
      });
      let written = written.await;
      cx.update(|cx| match written {
        Ok(()) => services::report_success(format!("Saved the log to {name}"), cx),
        Err(err) => services::report_failure(format!("Couldn't save the log: {err}"), cx),
      });
    })
    .detach();
  }

  fn render_line(&mut self, ix: usize, cx: &mut Context<'_, Self>) -> AnyElement {
    let Some((id, line)) = self
      .shown
      .get(ix)
      .and_then(|id| Some((*id, Rc::clone(self.line(*id)?))))
    else {
      return div().into_any_element();
    };
    let theme = cx.theme();
    let marks = line.marks.iter();
    let marks = marks.map(|(range, mark)| (range.clone(), style_of(*mark, line.level, cx)));
    let found = HighlightStyle {
      background_color: Some(theme.warning.opacity(0.35)),
      ..HighlightStyle::default()
    };
    let found = find(&line.text, &self.filter.text)
      .into_iter()
      .map(|range| (range, found));
    let selected = self.selection.iter().filter_map(|selection| {
      let range = selection.within(id, line.text.len());
      let style = HighlightStyle {
        background_color: Some(theme.selection),
        ..HighlightStyle::default()
      };
      (!range.is_empty()).then_some((range, style))
    });
    let highlights: Vec<_> = combine_highlights(marks, found).collect();
    let highlights: Vec<_> = combine_highlights(highlights, selected).collect();
    let text = StyledText::new(SharedString::from(Arc::clone(&line.text))).with_highlights(highlights);
    let (layout, layouts) = (text.layout().clone(), Rc::clone(&self.layouts));
    let is_unfolded = self.unfolded.contains(&id);
    let level = line.level.filter(|level| *level >= Level::Warn);

    let row = h_flex()
      .items_start()
      .gap_3()
      .px_4()
      .py(rems(0.1))
      .border_l_2()
      .border_color(level.map_or_else(gpui_kit::transparent_black, |level| level_color(level, cx)))
      .when(level == Some(Level::Error), |el| el.bg(theme.danger.opacity(0.07)))
      .when(self.has_times, |el| {
        let time = line.at.map(dockside_core::time::format_clock).unwrap_or_default();
        el.child(div().flex_shrink_0().text_color(theme.muted_foreground).child(time))
      })
      .children(line.source.as_ref().filter(|_| self.writers.len() > 1).map(|source| {
        div()
          .flex_shrink_0()
          .text_color(self.writer_color(source, cx))
          .child(SharedString::from(Arc::clone(source)))
      }))
      .child(
        div()
          .flex_1()
          .min_w_0()
          .when_else(
            self.wraps,
            Styled::whitespace_normal,
            |el| el.whitespace_nowrap().overflow_hidden(),
          )
          // Only what is on the screen can be asked where its letters are.
          .on_prepaint(move |_, _, _| {
            layouts.borrow_mut().insert(id, layout.clone());
          })
          .child(text),
      )
      .when(line.has_fields(), |el| {
        let icon = if is_unfolded {
          IconName::ChevronDown
        } else {
          IconName::ChevronRight
        };
        el.child(
          Button::new(("fields", id))
            .icon(icon)
            .ghost()
            .xsmall()
            .tooltip("Show all of it")
            .on_click(cx.listener(move |this, _, _, cx| {
              if !this.unfolded.remove(&id) {
                this.unfolded.insert(id);
              }
              // It would push what was opened out of view.
              this.list.pause_following_tail();
              this.list.remeasure_items(ix..ix + 1);
              cx.notify();
            })),
        )
      });
    v_flex()
      .w_full()
      .child(row)
      .when(is_unfolded, |el| {
        let block = code_block(format!("fields-{id}").into(), &line.raw, cx);
        el.child(
          div()
            .px_4()
            .py_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(block),
        )
      })
      .into_any_element()
  }

  fn writer_color(&self, writer: &Arc<str>, cx: &App) -> Hsla {
    let theme = cx.theme();
    let colors = [theme.cyan, theme.magenta, theme.blue, theme.green, theme.yellow];
    let ix = self
      .writers
      .iter()
      .position(|other| other == writer)
      .unwrap_or_default();
    readable_color(colors[ix % colors.len()], cx)
  }

  fn render_toolbar(&self, cx: &mut Context<'_, Self>) -> Div {
    let view = cx.entity();
    let picker = source_picker(&self.sources, self.selected, move |ix, _, cx| {
      view.update(cx, |this, cx| {
        this.selected = ix;
        this.request.source = this.sources.get(ix).cloned();
        this.restart(cx);
      });
    });
    let levels = [
      ("All levels", None),
      ("Information and up", Some(Level::Info)),
      ("Warnings and errors", Some(Level::Warn)),
      ("Errors", Some(Level::Error)),
    ];
    let chosen = levels.iter().find(|(_, level)| *level == self.filter.level);
    let view = cx.entity();
    let level = Button::new("level")
      .label(chosen.map_or("All levels", |(label, _)| label))
      .outline()
      .small()
      .dropdown_caret(true)
      .dropdown_menu(move |menu, _, cx| {
        let current = view.read(cx).filter.level;
        levels.iter().fold(menu, |menu, (label, level)| {
          let (view, level) = (view.clone(), *level);
          let item = PopupMenuItem::new(*label).checked(level == current);
          menu.item(item.on_click(move |_, _, cx| {
            view.update(cx, |this, cx| {
              this.filter.level = level;
              this.show_matches(cx);
            });
          }))
        })
      });
    pane_toolbar(cx)
      .gap_2()
      .children(picker)
      .children((self.writers.len() > 1).then(|| self.render_writers(cx)))
      .child(
        div().flex_1().min_w_0().child(
          Input::new(&self.input)
            .small()
            .cleanable(true)
            .aria_label("Filter lines")
            .prefix(Icon::new(AppIcon::Search).small()),
        ),
      )
      .child(level)
      .child(
        Button::new("clear")
          .icon(Icon::new(AppIcon::Trash))
          .ghost()
          .small()
          .tooltip("Clear")
          .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
      )
      .child(self.render_menu(cx))
  }

  /// Chooses whose lines to show, of those who wrote any.
  fn render_writers(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let chosen: Vec<_> = self.filter.writers.iter().collect();
    let label = match chosen[..] {
      [] => "Everyone".into(),
      [one] => SharedString::from(Arc::clone(one)),
      _ => format!("{} of {}", chosen.len(), self.writers.len()).into(),
    };
    let view = cx.entity();
    Button::new("writers")
      .label(label)
      .outline()
      .small()
      .dropdown_caret(true)
      .tooltip("Whose lines to show")
      .dropdown_menu(move |menu, _, cx| {
        let this = view.read(cx);
        let mut writers = this.writers.clone();
        writers.sort();
        let chosen = this.filter.writers.clone();
        let everyone = view.clone();
        let menu = menu
          .scrollable(true)
          .item(
            PopupMenuItem::new("Everyone")
              .checked(chosen.is_empty())
              .on_click(move |_, _, cx| {
                everyone.update(cx, |this, cx| {
                  this.filter.writers.clear();
                  this.show_matches(cx);
                });
              }),
          );
        writers.into_iter().fold(menu.separator(), |menu, writer| {
          let (view, is_chosen) = (view.clone(), chosen.contains(&writer));
          let item = PopupMenuItem::new(SharedString::from(Arc::clone(&writer))).checked(is_chosen);
          menu.item(item.on_click(move |_, _, cx| {
            view.update(cx, |this, cx| {
              if !this.filter.writers.remove(&writer) {
                this.filter.writers.insert(Arc::clone(&writer));
              }
              this.show_matches(cx);
            });
          }))
        })
      })
  }

  fn render_menu(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let view = cx.entity();
    let has_previous = self.has_previous;
    Button::new("log-options")
      .icon(IconName::Ellipsis)
      .ghost()
      .small()
      .tooltip("Options")
      .dropdown_menu(move |menu, _, cx| {
        let this = view.read(cx);
        let choice = |label: &'static str, is_on: bool, change: fn(&mut Self, &mut Context<'_, Self>)| {
          let view = view.clone();
          PopupMenuItem::new(label)
            .checked(is_on)
            .on_click(move |_, _, cx| view.update(cx, change))
        };
        let menu = menu
          .item(choice("Timestamps", this.has_times, |this, cx| {
            this.has_times = !this.has_times;
            this.list.remeasure();
            cx.notify();
          }))
          .item(choice("Wrap lines", this.wraps, |this, cx| {
            this.wraps = !this.wraps;
            this.list.remeasure();
            cx.notify();
          }));
        let menu = if has_previous {
          menu.item(choice(
            "Run before the last restart",
            this.request.previous,
            |this, cx| {
              this.request.previous = !this.request.previous;
              this.restart(cx);
            },
          ))
        } else {
          menu
        };
        menu
          .separator()
          .item(choice("Reload", false, Self::restart))
          .item(choice("Save as…", false, |this, cx| this.save(cx)))
      })
  }

  fn render_status(&self, cx: &App) -> Div {
    let theme = cx.theme();
    let all = self.lines.len();
    let plural = if all == 1 { "" } else { "s" };
    let count = if self.shown.len() == all {
      format!("{all} line{plural}")
    } else {
      format!("{} of {all} line{plural}", self.shown.len())
    };
    h_flex()
      .flex_shrink_0()
      .justify_between()
      .gap_4()
      .px_4()
      .py_1()
      .border_t_1()
      .border_color(theme.border)
      .text_xs()
      .text_color(theme.muted_foreground)
      .child(div().flex_shrink_0().child(count))
      .child(div().min_w_0().truncate().child(match &self.ending {
        Some(ending) => ending.clone(),
        None => "Live".into(),
      }))
  }
}

fn level_color(level: Level, cx: &App) -> Hsla {
  let theme = cx.theme();
  match level {
    Level::Error => theme.danger,
    Level::Warn => theme.warning,
    Level::Info => theme.info,
    Level::Debug | Level::Trace => theme.muted_foreground,
  }
}

fn style_of(mark: Mark, level: Option<Level>, cx: &App) -> HighlightStyle {
  let theme = cx.theme();
  let colored = |color: Hsla| HighlightStyle {
    color: Some(color),
    ..HighlightStyle::default()
  };
  let syntax = |name: &str| theme.highlight_theme.style(name).unwrap_or_default();
  match mark {
    Mark::Level => HighlightStyle {
      font_weight: Some(FontWeight::SEMIBOLD),
      ..colored(level.map_or(theme.foreground, |level| level_color(level, cx)))
    },
    Mark::Name => colored(theme.muted_foreground),
    Mark::Text => syntax("string"),
    Mark::Number => syntax("number"),
    Mark::Link => HighlightStyle {
      underline: Some(UnderlineStyle {
        thickness: px(1.),
        ..UnderlineStyle::default()
      }),
      ..colored(theme.link)
    },
    Mark::Styled(style) => HighlightStyle {
      color: style.color.map(|color| ansi_color(color, cx)),
      font_weight: style.is_bold.then_some(FontWeight::BOLD),
      font_style: style.is_italic.then_some(FontStyle::Italic),
      underline: style.is_underlined.then(|| UnderlineStyle {
        thickness: px(1.),
        ..UnderlineStyle::default()
      }),
      fade_out: style.is_faint.then_some(0.4),
      ..HighlightStyle::default()
    },
  }
}

/// The theme's version of a color, since programs assume a black terminal.
fn ansi_color(color: AnsiColor, cx: &App) -> Hsla {
  let theme = cx.theme();
  let color = match color {
    AnsiColor::Named(index) => match index % 8 {
      1 => theme.red,
      2 => theme.green,
      3 => theme.yellow,
      4 => theme.blue,
      5 => theme.magenta,
      6 => theme.cyan,
      0 => theme.muted_foreground,
      _ => theme.foreground,
    },
    AnsiColor::Rgb(r, g, b) => {
      let part = |part: u8| f32::from(part) / 255.;
      Rgba {
        r: part(r),
        g: part(g),
        b: part(b),
        a: 1.,
      }
      .into()
    }
  };
  readable_color(color, cx)
}

/// Not every color of a theme is meant for text.
fn readable_color(color: Hsla, cx: &App) -> Hsla {
  let theme = cx.theme();
  readable(color, theme.foreground, &[theme.background])
}

impl Render for LogsPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    self.layouts.borrow_mut().clear();
    let is_following = self.list.is_following_tail();
    if is_following {
      self.unseen = 0;
    }
    let view = cx.entity();
    let body = if self.shown.is_empty() {
      let (title, text) = if !self.lines.is_empty() {
        ("No matches", "No line passes the filter.".into())
      } else if let Some(ending) = &self.ending {
        ("Nothing was written", ending.clone())
      } else {
        ("Nothing yet", "Lines show up here as they are written.".into())
      };
      message(Icon::new(AppIcon::Logs), title, text, cx).into_any_element()
    } else {
      div()
        .id("log-lines")
        .size_full()
        .py_2()
        .text_xs()
        .font_family(cx.theme().mono_font_family.clone())
        .cursor_text()
        .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
          if event.pressed_button == Some(MouseButton::Left) {
            this.drag(event.position, cx);
          }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.release(cx)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.release(cx)))
        .child(
          list(self.list.clone(), move |ix, _, cx| {
            view.update(cx, |this, cx| this.render_line(ix, cx))
          })
          .size_full(),
        )
        .vertical_scrollbar(&self.list)
        .into_any_element()
    };
    v_flex()
      .size_full()
      .key_context("Logs")
      .track_focus(&self.focus)
      .on_key_down(cx.listener(Self::on_key))
      .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
        this.input.update(cx, |input, cx| input.focus(window, cx));
      }))
      .child(self.render_toolbar(cx))
      .child(
        div()
          .relative()
          .flex_1()
          .min_h_0()
          .child(body)
          .when(!is_following && !self.shown.is_empty(), |el| {
            let label = match self.unseen {
              0 => "Latest".to_string(),
              1 => "1 new line".to_string(),
              count => format!("{count} new lines"),
            };
            el.child(
              h_flex().absolute().bottom_3().w_full().justify_center().child(
                Button::new("latest")
                  .icon(IconName::ArrowDown)
                  .label(label)
                  .primary()
                  .small()
                  .on_click(cx.listener(|this, _, _, cx| this.follow(cx))),
              ),
            )
          }),
      )
      .child(self.render_status(cx))
  }
}

#[cfg(test)]
mod tests {
  use gpui_kit::TestAppContext;

  use super::*;

  #[gpui_kit::test]
  fn what_is_filtered_can_be_selected_and_copied(cx: &mut TestAppContext) {
    cx.update(|cx| {
      gpui_kit::init(cx);
      crate::state::init_settings(cx);
    });
    let start: StartLogs = Rc::new(|_, chunks, _| {
      let text = "INFO one\nERROR two\n  at x\nWARN three\n";
      chunks.try_send(LogChunk::new(text)).unwrap();
      Task::ready(Ok(()))
    });
    let window = cx.add_empty_window();
    let pane = window.update(|window, cx| LogsPane::open(Vec::new(), false, start, window, cx));
    let pane = pane.view.downcast::<LogsPane>().unwrap();
    window.executor().advance_clock(FRAME * 4);
    window.run_until_parked();
    pane.update(window, |pane, cx| {
      assert_eq!(pane.shown.len(), 4);
      assert!(pane.ending.is_some());
      pane.filter.level = Some(Level::Error);
      pane.show_matches(cx);
      assert_eq!(pane.shown.len(), 2);
      pane.select_all(cx);
      assert_eq!(pane.selected_text().as_deref(), Some("ERROR two\n  at x"));
      pane.clear(cx);
      assert_eq!(pane.selected_text(), None);
      pane.push(vec![LogLine::parse("ERROR four", None)], cx);
      assert_eq!(pane.shown, [4]);
    });
  }

  #[gpui_kit::test]
  fn several_pasts_are_read_as_one(cx: &mut TestAppContext) {
    cx.update(|cx| {
      gpui_kit::init(cx);
      crate::state::init_settings(cx);
    });
    let start: StartLogs = Rc::new(|_, _, _| Task::ready(Ok(())));
    let window = cx.add_empty_window();
    let pane = window.update(|window, cx| LogsPane::open(Vec::new(), false, start, window, cx));
    let pane = pane.view.downcast::<LogsPane>().unwrap();
    pane.update(window, |pane, cx| {
      let line = |second: u8, text: &str| LogLine::parse(&format!("2026-12-26T01:00:0{second}Z {text}"), None);
      pane.push(vec![line(1, "a"), line(3, "c")], cx);
      pane.push(vec![line(2, "b"), line(4, "d")], cx);
      let texts: Vec<_> = pane.lines.iter().map(|line| line.text.to_string()).collect();
      assert_eq!(texts, ["a", "b", "c", "d"]);
      assert_eq!(pane.shown.len(), 4);
    });
  }

  #[test]
  fn matches_ignore_case_and_letters_of_any_size() {
    assert_eq!(find("Error: ERROR é", "error"), [0..5, 7..12]);
    assert_eq!(find("é É", "é"), [0..2, 3..5]);
    assert_eq!(find("abc", ""), Vec::<Range<usize>>::new());
    assert_eq!(find("ab", "abc"), Vec::<Range<usize>>::new());
  }

  #[test]
  fn filters_keep_lines_at_least_as_bad() {
    let line = |text: &str| LogLine::parse(text, None);
    let filter = Filter {
      text: "db".into(),
      level: Some(Level::Warn),
      ..Filter::default()
    };
    assert!(filter.matches(&line("ERROR DB gone")));
    assert!(!filter.matches(&line("INFO db fine")));
    assert!(!filter.matches(&line("db")));
    assert!(!filter.matches(&line("ERROR gone")));
  }

  #[test]
  fn filters_keep_the_lines_of_who_was_chosen() {
    let line = |writer: Option<&str>| {
      let mut line = LogLine::parse("hello", None);
      line.source = writer.map(Into::into);
      line
    };
    let filter = Filter {
      writers: HashSet::from(["web".into(), "db".into()]),
      ..Filter::default()
    };
    assert!(filter.matches(&line(Some("db"))));
    assert!(!filter.matches(&line(Some("cache"))));
    assert!(!filter.matches(&line(None)));
    assert!(Filter::default().matches(&line(None)));
  }

  #[test]
  fn a_selection_may_be_dragged_either_way() {
    let selection = |anchor, head| Selection {
      anchor,
      head,
      is_dragged: false,
    };
    for selection in [selection((1, 3), (3, 2)), selection((3, 2), (1, 3))] {
      assert_eq!(selection.within(0, 9), 0..0);
      assert_eq!(selection.within(1, 9), 3..9);
      assert_eq!(selection.within(2, 9), 0..9);
      assert_eq!(selection.within(3, 9), 0..2);
    }
    assert_eq!(selection((1, 0), (1, usize::MAX)).within(1, 4), 0..4);
  }

  #[test]
  fn words_end_at_spaces_and_signs() {
    assert_eq!(word_at("GET /a/b 200", 6), 4..8);
    assert_eq!(word_at("(é)", 1), 1..3);
    assert_eq!(word_at("a b", 3), 2..3);
    assert_eq!(word_at("", 0), 0..0);
  }
}
