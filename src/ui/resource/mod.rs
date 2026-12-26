//! The one way Dockside shows a collection: a filterable, sortable table with
//! a detail pane beside it.
//!
//! A type describes itself through [`Resource`]; [`ResourceScreen`] supplies
//! layout, selection, keyboard navigation, menus and loading states, so every
//! screen behaves alike.

mod detail;
mod info;
mod logs;
mod panes;
mod processes;
mod rows;
mod screen;
mod shell;
mod stats;
mod table;
mod yaml;

use std::cmp::Ordering;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::Icon;
use gpui_kit::{AnyElement, AnyView, App, IntoElement, SharedString, Window};

pub use detail::{message, pane_scroll, section_title};
pub use info::{Fact, Item, Section, command_block};
pub use logs::{LogRequest, LogsPane};
pub use panes::TextPane;
pub(super) use panes::pane_toolbar;
pub use processes::ProcessPane;
pub use rows::RowTable;
pub use screen::ResourceScreen;
pub use shell::{ShellPane, StartShell};
pub use stats::{History, stat_card, stat_cards};
pub use yaml::{YamlPane, YamlSource};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, LoadState, StateChanged};
use crate::ui::components::{Tone, render_error};
use crate::ui::destructive::Destructive;

/// How a kind of resource is named in the interface.
#[derive(Debug, Clone, Copy)]
pub struct Noun {
  pub one: &'static str,
  pub many: &'static str,
}

impl Noun {
  pub fn count(self, n: usize) -> String {
    format!("{n} {}", if n == 1 { self.one } else { self.many })
  }
}

#[derive(Debug, Clone, Copy)]
pub struct ColumnSpec {
  pub key: &'static str,
  pub name: &'static str,
  /// Starting width in pixels at the default font size; users can resize.
  pub width: f32,
  /// Hidden while the detail pane is open.
  pub secondary: bool,
}

impl ColumnSpec {
  pub const fn new(key: &'static str, name: &'static str, width: f32) -> Self {
    Self {
      key,
      name,
      width,
      secondary: false,
    }
  }

  pub const fn secondary(mut self) -> Self {
    self.secondary = true;
    self
  }
}

/// The value of one table cell.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
  /// Identifies the row.
  Name(SharedString),
  Text(SharedString),
  /// Identifiers, schedules and other text read character by character.
  Code(SharedString),
  Status(SharedString, Tone),
  /// Text whose order is not alphabetical, such as ages and sizes.
  Ranked(SharedString, i64),
  /// Labels, and the URL each opens if it has one.
  Links(Vec<(SharedString, Option<SharedString>)>),
  /// Text that opens a URL.
  Link(SharedString, SharedString),
  /// A status whose order is not alphabetical, such as a severity.
  RankedStatus(SharedString, Tone, i64),
  /// [`Self::Ranked`] that stands out.
  RankedText(SharedString, Tone, i64),
}

impl Cell {
  pub fn text(text: impl Into<SharedString>) -> Self {
    Self::Text(text.into())
  }

  /// Text, or nothing when there is no value.
  pub fn optional(text: Option<&String>) -> Self {
    Self::Text(text.cloned().unwrap_or_default().into())
  }

  /// What the filter matches and a screen reader says.
  pub fn label(&self) -> SharedString {
    match self {
      Self::Name(text)
      | Self::Text(text)
      | Self::Code(text)
      | Self::Status(text, _)
      | Self::Ranked(text, _)
      | Self::Link(text, _)
      | Self::RankedStatus(text, ..)
      | Self::RankedText(text, ..) => text.clone(),
      Self::Links(links) => {
        let labels: Vec<&str> = links.iter().map(|(label, _)| label.as_ref()).collect();
        labels.join(", ").into()
      }
    }
  }
}

/// Where a cell goes among others of its column.
#[derive(Debug, PartialEq, Eq)]
enum SortKey {
  Rank(i64),
  Label(SharedString),
}

impl SortKey {
  fn of(cell: &Cell) -> Self {
    match cell {
      Cell::Ranked(_, rank) | Cell::RankedStatus(.., rank) | Cell::RankedText(.., rank) => Self::Rank(*rank),
      other => Self::Label(other.label()),
    }
  }
}

impl PartialOrd for SortKey {
  fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
    Some(self.cmp(other))
  }
}

impl Ord for SortKey {
  fn cmp(&self, other: &Self) -> Ordering {
    match (self, other) {
      (Self::Rank(a), Self::Rank(b)) => a.cmp(b),
      (Self::Rank(_), Self::Label(_)) => Ordering::Less,
      (Self::Label(_), Self::Rank(_)) => Ordering::Greater,
      // Labels that only differ in case or zeros are different all the same.
      (Self::Label(a), Self::Label(b)) => natural_cmp(a, b).then_with(|| a.cmp(b)),
    }
  }
}

/// Case-insensitive order that sorts `web-10` after `web-9`.
pub(crate) fn natural_cmp(a: &str, b: &str) -> Ordering {
  let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
  loop {
    let (Some(x), Some(y)) = (a.peek().copied(), b.peek().copied()) else {
      return a.peek().is_some().cmp(&b.peek().is_some());
    };
    let order = if x.is_ascii_digit() && y.is_ascii_digit() {
      take_number(&mut a).cmp(&take_number(&mut b))
    } else {
      a.next();
      b.next();
      x.to_lowercase().cmp(y.to_lowercase())
    };
    if order != Ordering::Equal {
      return order;
    }
  }
}

fn take_number(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> u128 {
  let mut number = 0u128;
  while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
    number = number.saturating_mul(10).saturating_add(digit.into());
    chars.next();
  }
  number
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// A command on one resource. The row menu, the context menu and the detail
/// pane all show the same list.
#[derive(Clone)]
pub struct Action {
  pub label: SharedString,
  pub icon: Icon,
  /// Offered as a button in the detail pane, not only in menus.
  pub prominent: bool,
  pub destructive: bool,
  run: Run,
}

impl Action {
  pub fn new(
    label: impl Into<SharedString>,
    icon: impl Into<Icon>,
    run: impl Fn(&mut Window, &mut App) + 'static,
  ) -> Self {
    Self {
      label: label.into(),
      icon: icon.into(),
      prominent: false,
      destructive: false,
      run: Rc::new(run),
    }
  }

  #[must_use]
  pub fn prominent(mut self) -> Self {
    self.prominent = true;
    self
  }

  #[must_use]
  pub fn destructive(mut self) -> Self {
    self.destructive = true;
    self
  }

  pub fn run(&self, window: &mut Window, cx: &mut App) {
    (self.run)(window, cx);
  }
}

type RunOnAll = fn(Vec<String>, &mut Window, &mut App);

/// A command on every ticked resource. It is given their ids.
#[derive(Clone)]
pub struct BulkAction {
  label: &'static str,
  icon: AppIcon,
  destructive: bool,
  run: RunOnAll,
}

impl BulkAction {
  pub fn new(label: &'static str, icon: AppIcon, run: RunOnAll) -> Self {
    Self {
      label,
      icon,
      destructive: false,
      run,
    }
  }

  #[must_use]
  pub fn destructive(mut self) -> Self {
    self.destructive = true;
    self
  }
}

/// The content of a detail tab. Lives until another resource is selected, or
/// longer while it holds unsaved edits.
pub struct Pane {
  pub view: AnyView,
  is_dirty: Box<dyn Fn(&App) -> bool>,
  on_started: Box<dyn Fn(&mut App)>,
}

impl Pane {
  pub fn new(view: impl Into<AnyView>) -> Self {
    Self {
      view: view.into(),
      is_dirty: Box::new(|_| false),
      on_started: Box::new(|_| {}),
    }
  }

  /// What to do when the resource runs again after it had stopped.
  #[must_use]
  pub fn on_started(mut self, run: impl Fn(&mut App) + 'static) -> Self {
    self.on_started = Box::new(run);
    self
  }

  #[must_use]
  pub fn dirty_when(mut self, is_dirty: impl Fn(&App) -> bool + 'static) -> Self {
    self.is_dirty = Box::new(is_dirty);
    self
  }
}

/// Delete every ticked row. `delete` says how to delete one, or `None` for a
/// row that has to stay.
pub fn delete_ticked<R: Resource>(
  ids: &[String],
  consequence: impl Into<String>,
  delete: impl Fn(&R) -> Option<Destructive>,
  window: &mut Window,
  cx: &mut App,
) {
  let ticked = R::all(cx)
    .into_iter()
    .filter(|row| ids.iter().any(|id| *id == *row.id()));
  let items = ticked.filter_map(|row| delete(&row)).collect();
  match Destructive::several(R::NOUN.many, consequence, items) {
    Some(delete) => delete.request(window, cx),
    None => services::report_failure(format!("None of these {} can be deleted", R::NOUN.many), cx),
  }
}

pub struct Create {
  pub label: &'static str,
  pub open: fn(&mut Window, &mut App),
}

pub trait Resource: Clone + 'static {
  const NOUN: Noun;
  const ICON: AppIcon;
  const COLUMNS: &'static [ColumnSpec];
  const TABS: &'static [DetailTab];
  /// How to open the dialog that creates one, if Dockside can.
  const CREATE: Option<Create> = None;

  /// Stable across refreshes and unique within the list.
  fn id(&self) -> SharedString;
  /// The tabs this one has something to show in, if not all of them.
  fn tabs(&self) -> &'static [DetailTab] {
    Self::TABS
  }
  fn title(&self) -> SharedString;
  fn cell(&self, column: &'static str, cx: &App) -> Cell;
  fn status(&self) -> Option<(SharedString, Tone)>;
  fn sections(&self, cx: &App) -> Vec<Section>;
  fn actions(&self, cx: &App) -> Vec<Action>;
  /// Commands on several at once. Rows can be ticked when there are any.
  fn bulk_actions() -> Vec<BulkAction> {
    Vec::new()
  }
  /// Commands on the collection as a whole, offered beside the filter.
  fn collection_actions() -> Vec<Action> {
    Vec::new()
  }
  /// Something about the whole collection worth showing next to its count.
  fn collection_note(_cx: &App) -> Option<String> {
    None
  }
  /// The details are about to show, so load what the list doesn't have.
  fn opened(&self, _cx: &mut App) {}
  /// Build the content of `tab`. Never called for [`DetailTab::Info`], which
  /// shows [`sections`](Self::sections).
  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane>;

  fn all(cx: &App) -> Vec<Self>;
  fn load_state(cx: &App) -> LoadState;
  fn refresh(cx: &mut App);
  /// What to show instead of an empty list when listing failed.
  fn render_failure(error: &str, cx: &App) -> AnyElement {
    render_error(Self::NOUN.many, error, |_, _, cx| Self::refresh(cx), cx).into_any_element()
  }
  /// What to show when there are none, if there is more to say than that.
  fn render_empty(_cx: &App) -> Option<AnyElement> {
    None
  }
  /// Called regularly while the screen is visible, for measurements that no
  /// event announces.
  fn poll(_cx: &mut App) {}
  /// How long to wait between two calls of [`poll`](Self::poll).
  fn poll_interval(_cx: &App) -> Duration {
    Duration::from_secs(15)
  }
  fn selected_id(cx: &App) -> Option<SharedString>;
  fn select(selected: Option<&Self>, cx: &mut App);
  /// Whether `event` can change the list or the selection.
  fn is_affected_by(event: &StateChanged) -> bool;
  /// Take the tab another part of the app asked to open for this resource.
  fn take_requested_tab(&self, cx: &mut App) -> Option<DetailTab> {
    services::take_requested_tab(&self.id(), cx)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn numbers_inside_names_sort_by_value() {
    let mut names = ["web-10", "Web-9", "api", "web-1"];
    names.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(names, ["api", "web-1", "Web-9", "web-10"]);
    assert_eq!(natural_cmp("a", "ab"), Ordering::Less);
    assert_eq!(natural_cmp("", ""), Ordering::Equal);
  }

  #[test]
  fn ranked_cells_ignore_their_text() {
    let day = Cell::Ranked("1d".into(), 86_400);
    let minutes = Cell::Ranked("50m".into(), 3_000);
    assert!(SortKey::of(&day) > SortKey::of(&minutes));
  }

  #[test]
  fn nouns_agree_with_their_count() {
    let noun = Noun {
      one: "ingress",
      many: "ingresses",
    };
    assert_eq!(noun.count(1), "1 ingress");
    assert_eq!(noun.count(0), "0 ingresses");
  }

  #[test]
  fn cells_of_different_kinds_have_one_order() {
    // Sorting may panic when two cells are in a circle.
    let cells = [
      Cell::Ranked("9".into(), 1),
      Cell::text("5"),
      Cell::Ranked("1".into(), 2),
    ];
    let mut keys: Vec<SortKey> = cells.iter().map(SortKey::of).collect();
    keys.sort();
    assert_eq!(keys, [SortKey::Rank(1), SortKey::Rank(2), SortKey::Label("5".into())]);
  }
}
