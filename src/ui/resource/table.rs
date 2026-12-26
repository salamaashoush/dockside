use std::cmp::Reverse;
use std::collections::HashSet;

use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::{
  ActiveTheme, IconName, Sizable,
  button::{Button, ButtonVariants},
  checkbox::Checkbox,
  h_flex,
};
use gpui_kit::{
  AnyElement, App, Context, FontWeight, IntoElement, Pixels, SharedString, Styled, Window, div, prelude::*, px,
};

use super::{Action, Cell, ColumnSpec, Resource, SortKey};
use crate::ui::components::{Tone, link_chip, meta_chip, status_dot};

const ACTIONS_WIDTH: f32 = 44.;
const TICK_WIDTH: f32 = 40.;
/// The first column gives way to the others down to this.
const NARROWEST: f32 = 110.;
/// Below this a list beside its details has no room for a menu in each row,
/// which a right click and the details have too.
const CRAMPED: f32 = 420.;

/// What a column shows.
enum Part {
  Tick,
  Value(&'static ColumnSpec),
  Actions,
}

/// Rows after filtering and sorting. Recomputed when an input changes, never
/// while painting.
pub(super) struct ResourceTable<R: Resource> {
  rows: Vec<R>,
  total: usize,
  filter: String,
  sort: Option<(&'static str, bool)>,
  can_tick: bool,
  ticked: HashSet<SharedString>,
  /// The detail pane is open, so only primary columns fit.
  compact: bool,
  /// Width the columns share. Zero until the first layout.
  available: Pixels,
}

impl<R: Resource> ResourceTable<R> {
  pub fn new() -> Self {
    Self {
      rows: Vec::new(),
      total: 0,
      filter: String::new(),
      sort: None,
      can_tick: !R::bulk_actions().is_empty(),
      ticked: HashSet::new(),
      compact: false,
      available: px(0.),
    }
  }

  pub fn rows(&self) -> &[R] {
    &self.rows
  }

  pub fn ticked(&self) -> &HashSet<SharedString> {
    &self.ticked
  }

  pub fn untick_all(&mut self) {
    self.ticked.clear();
  }

  fn tick(&mut self, id: SharedString) {
    if !self.ticked.remove(&id) {
      self.ticked.insert(id);
    }
  }

  /// Tick every row that is shown, or none when all of them already are.
  fn tick_shown(&mut self) {
    let shown: HashSet<SharedString> = self.rows.iter().map(R::id).collect();
    if shown.is_subset(&self.ticked) {
      self.ticked.clear();
    } else {
      self.ticked.extend(shown);
    }
  }

  pub fn total(&self) -> usize {
    self.total
  }

  pub fn filter(&self) -> &str {
    &self.filter
  }

  pub fn set_filter(&mut self, filter: &str) {
    self.filter = filter.trim().to_lowercase();
  }

  /// Returns whether the visible columns changed.
  pub fn set_compact(&mut self, compact: bool) -> bool {
    std::mem::replace(&mut self.compact, compact) != compact
  }

  /// Returns whether the columns need laying out again.
  pub fn set_available(&mut self, available: Pixels) -> bool {
    let changed = (self.available - available).abs() > px(1.);
    if changed {
      self.available = available;
    }
    changed
  }

  /// Decided while drawing, when the table can't lose a column any more, so
  /// the column stays and takes no width.
  fn has_actions(&self) -> bool {
    !self.compact || self.available >= px(CRAMPED)
  }

  /// The first column takes whatever width the others leave.
  fn width(&self, spec: &ColumnSpec) -> Pixels {
    if !self.is_first(spec) {
      return px(spec.width);
    }
    let tick = if self.can_tick { TICK_WIDTH } else { 0. };
    let actions = if self.has_actions() { ACTIONS_WIDTH } else { 0. };
    let total: f32 = self.columns().map(|column| column.width).sum::<f32>() + actions + tick;
    // Beside the details there is nowhere to scroll to.
    let narrowest = if self.compact { NARROWEST } else { spec.width };
    px(narrowest).max(px(spec.width) + self.available - px(total))
  }

  pub fn reload(&mut self, cx: &App) {
    let mut rows = R::all(cx);
    self.total = rows.len();
    if !self.ticked.is_empty() {
      let existing: HashSet<SharedString> = rows.iter().map(R::id).collect();
      self.ticked.retain(|id| existing.contains(id));
    }
    if !self.filter.is_empty() {
      rows.retain(|row| matches(row, &self.filter, cx));
    }
    if let Some((key, ascending)) = self.sort {
      // Sorting is stable, so equal cells keep the source's order. Each cell
      // is made once, not for every comparison.
      if ascending {
        rows.sort_by_cached_key(|row| SortKey::of(&row.cell(key, cx)));
      } else {
        rows.sort_by_cached_key(|row| Reverse(SortKey::of(&row.cell(key, cx))));
      }
    }
    self.rows = rows;
  }

  fn columns(&self) -> impl Iterator<Item = &'static ColumnSpec> + use<R> {
    let compact = self.compact;
    R::COLUMNS.iter().filter(move |column| !(compact && column.secondary))
  }

  fn is_first(&self, spec: &ColumnSpec) -> bool {
    self.columns().next().is_some_and(|first| first.key == spec.key)
  }

  fn part(&self, col_ix: usize) -> Part {
    let value_ix = if self.can_tick {
      match col_ix.checked_sub(1) {
        None => return Part::Tick,
        Some(ix) => ix,
      }
    } else {
      col_ix
    };
    self.columns().nth(value_ix).map_or(Part::Actions, Part::Value)
  }
}

/// Every word of the filter must appear in some cell.
fn matches<R: Resource>(row: &R, filter: &str, cx: &App) -> bool {
  let cells: Vec<String> = R::COLUMNS
    .iter()
    .map(|column| row.cell(column.key, cx).label().to_lowercase())
    .collect();
  filter
    .split_whitespace()
    .all(|word| cells.iter().any(|cell| cell.contains(word)))
}

/// Add `actions` to a menu, separating the destructive ones.
pub(super) fn action_menu(mut menu: PopupMenu, actions: Vec<Action>) -> PopupMenu {
  let (destructive, ordinary): (Vec<_>, Vec<_>) = actions.into_iter().partition(|action| action.destructive);
  let separate = !ordinary.is_empty() && !destructive.is_empty();
  let item = |action: Action| {
    let entry = PopupMenuItem::new(action.label.clone()).icon(action.icon.clone());
    let entry = if action.destructive { entry.danger() } else { entry };
    entry.on_click(move |_, window, cx| action.run(window, cx))
  };
  for action in ordinary {
    menu = menu.item(item(action));
  }
  if separate {
    menu = menu.separator();
  }
  for action in destructive {
    menu = menu.item(item(action));
  }
  menu
}

pub(super) fn render_status(label: SharedString, tone: Tone, cx: &App) -> impl IntoElement {
  h_flex()
    .gap_2()
    .min_w_0()
    .child(status_dot(tone, cx))
    .child(div().truncate().child(label))
}

/// `row` identifies the row among those shown with it.
pub(super) fn render_cell(cell: Cell, is_first: bool, row: &SharedString, cx: &App) -> AnyElement {
  let theme = cx.theme();
  let content = match cell {
    Cell::Name(text) => div()
      .truncate()
      .font_weight(FontWeight::MEDIUM)
      .child(text)
      .into_any_element(),
    Cell::Text(text) | Cell::Ranked(text, _) => div()
      .truncate()
      .text_color(theme.muted_foreground)
      .child(text)
      .into_any_element(),
    Cell::RankedText(text, tone, _) => div()
      .truncate()
      .text_color(tone.color(cx))
      .child(text)
      .into_any_element(),
    Cell::Code(text) => div()
      .truncate()
      .font_family(theme.mono_font_family.clone())
      .text_color(theme.muted_foreground)
      .child(text)
      .into_any_element(),
    Cell::Status(label, tone) | Cell::RankedStatus(label, tone, _) => render_status(label, tone, cx).into_any_element(),
    Cell::Link(label, url) => {
      let id = SharedString::from(format!("{row}-{label}"));
      h_flex()
        .overflow_hidden()
        .child(link_chip(id, label, url.to_string(), cx))
        .into_any_element()
    }
    Cell::Links(links) => h_flex()
      .gap_1()
      .overflow_hidden()
      .children(links.into_iter().map(|(label, url)| match url {
        Some(url) => {
          let id = SharedString::from(format!("{row}-{label}"));
          link_chip(id, label, url.to_string(), cx).into_any_element()
        }
        None => meta_chip(label, cx).into_any_element(),
      }))
      .into_any_element(),
  };
  if is_first {
    div().pl_2().min_w_0().child(content).into_any_element()
  } else {
    content
  }
}

impl<R: Resource> TableDelegate for ResourceTable<R> {
  fn columns_count(&self, _cx: &App) -> usize {
    self.columns().count() + 1 + usize::from(self.can_tick)
  }

  fn rows_count(&self, _cx: &App) -> usize {
    self.rows.len()
  }

  fn column(&self, col_ix: usize, _cx: &App) -> Column {
    let fixed = |key: &'static str, width: f32| Column::new(key, "").width(px(width)).resizable(false).movable(false);
    let spec = match self.part(col_ix) {
      Part::Tick => return fixed("tick", TICK_WIDTH),
      Part::Actions if self.has_actions() => return fixed("actions", ACTIONS_WIDTH),
      Part::Actions => return fixed("actions", 0.),
      Part::Value(spec) => spec,
    };
    let column = Column::new(spec.key, spec.name).width(self.width(spec)).movable(false);
    match self.sort {
      Some((key, true)) if key == spec.key => column.ascending(),
      Some((key, false)) if key == spec.key => column.descending(),
      _ => column.sortable(),
    }
  }

  fn render_th(
    &mut self,
    col_ix: usize,
    _window: &mut Window,
    cx: &mut Context<'_, TableState<Self>>,
  ) -> impl IntoElement {
    if matches!(self.part(col_ix), Part::Tick) {
      let all = !self.rows.is_empty() && self.rows.iter().all(|row| self.ticked.contains(&row.id()));
      return h_flex().h_full().pl_2().child(
        Checkbox::new("tick-all")
          .checked(all)
          .accessibility_label(format!("Select all {}", R::NOUN.many))
          .on_click(cx.listener(|table, _, _, cx| {
            table.delegate_mut().tick_shown();
            cx.notify();
          })),
      );
    }
    div()
      .w_full()
      .when(col_ix == 0, Styled::pl_2)
      .child(self.column(col_ix, cx).name)
  }

  fn perform_sort(
    &mut self,
    col_ix: usize,
    sort: ColumnSort,
    _window: &mut Window,
    cx: &mut Context<'_, TableState<Self>>,
  ) {
    self.sort = match (self.part(col_ix), sort) {
      (Part::Value(spec), ColumnSort::Ascending) => Some((spec.key, true)),
      (Part::Value(spec), ColumnSort::Descending) => Some((spec.key, false)),
      _ => None,
    };
    self.reload(cx);
    cx.notify();
  }

  fn context_menu(
    &mut self,
    row_ix: usize,
    menu: PopupMenu,
    _window: &mut Window,
    cx: &mut Context<'_, TableState<Self>>,
  ) -> PopupMenu {
    match self.rows.get(row_ix) {
      Some(row) => action_menu(menu, row.actions(cx)),
      None => menu,
    }
  }

  fn render_td(
    &mut self,
    row_ix: usize,
    col_ix: usize,
    _window: &mut Window,
    cx: &mut Context<'_, TableState<Self>>,
  ) -> impl IntoElement {
    let Some(row) = self.rows.get(row_ix) else {
      return div().into_any_element();
    };
    let id = row.id();
    let spec = match self.part(col_ix) {
      Part::Value(spec) => spec,
      Part::Tick => {
        let checked = self.ticked.contains(&id);
        return h_flex()
          .h_full()
          .pl_2()
          .child(
            Checkbox::new(SharedString::from(format!("tick-{id}")))
              .checked(checked)
              .accessibility_label(format!("Select {}", row.title()))
              .on_click(cx.listener(move |table, _, _, cx| {
                cx.stop_propagation();
                table.delegate_mut().tick(id.clone());
                cx.notify();
              })),
          )
          .into_any_element();
      }
      Part::Actions if !self.has_actions() => return div().into_any_element(),
      Part::Actions => {
        let row = row.clone();
        return h_flex()
          .justify_end()
          .child(
            Button::new(SharedString::from(format!("row-actions-{id}")))
              .icon(IconName::Ellipsis)
              .ghost()
              .xsmall()
              .tooltip(format!("Actions for {}", row.title()))
              .dropdown_menu(move |menu, _, cx| action_menu(menu, row.actions(cx))),
          )
          .into_any_element();
      }
    };
    render_cell(row.cell(spec.key, cx), col_ix == 0, &id, cx)
  }

  fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<'_, TableState<Self>>) -> impl IntoElement {
    div()
  }

  fn cell_label(&self, row_ix: usize, col_ix: usize, cx: &App) -> Option<SharedString> {
    let Part::Value(spec) = self.part(col_ix) else {
      return None;
    };
    Some(self.rows.get(row_ix)?.cell(spec.key, cx).label())
  }

  fn row_label(&self, row_ix: usize, _cx: &App) -> Option<SharedString> {
    Some(self.rows.get(row_ix)?.title())
  }
}
