use std::cmp::Reverse;
use std::rc::Rc;

use gpui_kit::component::menu::{DropdownMenu, PopupMenu};
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableState};
use gpui_kit::component::{
  ElementExt, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex,
};
use gpui_kit::{App, Context, Entity, IntoElement, Pixels, SharedString, Styled, Window, div, prelude::*, px};

use super::table::{action_menu, render_cell};
use super::{Action, Cell, ColumnSpec, SortKey};

const ACTIONS_WIDTH: f32 = 44.;

/// What can be done with the row that has this key.
type RowActions = Rc<dyn Fn(&SharedString, &App) -> Vec<Action>>;

/// A sortable table of values for use inside a pane.
pub struct RowTable {
  label: &'static str,
  table: Entity<TableState<Rows>>,
}

impl RowTable {
  pub fn new(label: &'static str, columns: &'static [ColumnSpec], window: &mut Window, cx: &mut App) -> Self {
    let rows = Rows {
      columns,
      keyed: Vec::new(),
      actions: None,
      sort: None,
      available: px(0.),
    };
    let table = cx.new(|cx| {
      TableState::new(rows, window, cx)
        .col_movable(false)
        .col_selectable(false)
        .row_selectable(false)
    });
    Self { label, table }
  }

  /// Sort by a column until the user sorts by another.
  pub fn sorted_by(self, key: &str, ascending: bool, cx: &mut App) -> Self {
    self.table.update(cx, |table, cx| {
      let rows = table.delegate_mut();
      let column = rows.columns.iter().position(|column| column.key == key);
      rows.sort = column.map(|column| (column, ascending));
      table.refresh(cx);
    });
    self
  }

  /// Offer actions in a menu on each row.
  pub fn actions(self, actions: RowActions, cx: &mut App) -> Self {
    self.table.update(cx, |table, cx| {
      table.delegate_mut().actions = Some(actions);
      table.refresh(cx);
    });
    self
  }

  pub fn len(&self, cx: &App) -> usize {
    self.table.read(cx).delegate().keyed.len()
  }

  /// Each row has one cell per column, in the same order.
  pub fn set_rows(&self, rows: Vec<Vec<Cell>>, cx: &mut App) {
    let keyed = rows.into_iter().enumerate();
    self.set_keyed_rows(keyed.map(|(ix, cells)| (ix.to_string().into(), cells)).collect(), cx);
  }

  /// Rows with what actions know them by.
  pub fn set_keyed_rows(&self, rows: Vec<(SharedString, Vec<Cell>)>, cx: &mut App) {
    self.table.update(cx, |table, cx| {
      let delegate = table.delegate_mut();
      delegate.keyed = rows;
      delegate.apply_sort();
      cx.notify();
    });
  }

  pub fn render(&self) -> impl IntoElement + use<> {
    let table = self.table.clone();
    div()
      .size_full()
      .on_prepaint(move |bounds, _, cx| {
        table.update(cx, |table, cx| {
          let available = bounds.size.width;
          if (table.delegate().available - available).abs() > px(1.) {
            table.delegate_mut().available = available;
            table.refresh(cx);
            cx.notify();
          }
        });
      })
      .child(
        DataTable::new(&self.table)
          .bordered(false)
          .stripe(false)
          .accessibility_label(self.label),
      )
  }
}

struct Rows {
  columns: &'static [ColumnSpec],
  keyed: Vec<(SharedString, Vec<Cell>)>,
  actions: Option<RowActions>,
  sort: Option<(usize, bool)>,
  available: Pixels,
}

impl Rows {
  fn apply_sort(&mut self) {
    if let Some((column, ascending)) = self.sort {
      if ascending {
        self.keyed.sort_by_cached_key(|(_, cells)| SortKey::of(&cells[column]));
      } else {
        self
          .keyed
          .sort_by_cached_key(|(_, cells)| Reverse(SortKey::of(&cells[column])));
      }
    }
  }
}

impl TableDelegate for Rows {
  fn columns_count(&self, _cx: &App) -> usize {
    self.columns.len() + usize::from(self.actions.is_some())
  }

  fn rows_count(&self, _cx: &App) -> usize {
    self.keyed.len()
  }

  fn column(&self, col_ix: usize, _cx: &App) -> Column {
    let Some(spec) = self.columns.get(col_ix) else {
      let column = Column::new("actions", "").width(px(ACTIONS_WIDTH));
      return column.resizable(false).movable(false);
    };
    // The first column takes whatever width the others leave.
    let width = if col_ix == 0 {
      let others: f32 = self.columns.iter().skip(1).map(|column| column.width).sum();
      let actions = if self.actions.is_some() { ACTIONS_WIDTH } else { 0. };
      px(spec.width).max(self.available - px(others + actions))
    } else {
      px(spec.width)
    };
    let column = Column::new(spec.key, spec.name).width(width).movable(false);
    match self.sort {
      Some((sorted, true)) if sorted == col_ix => column.ascending(),
      Some((sorted, false)) if sorted == col_ix => column.descending(),
      _ => column.sortable(),
    }
  }

  fn render_th(
    &mut self,
    col_ix: usize,
    _window: &mut Window,
    _cx: &mut Context<'_, TableState<Self>>,
  ) -> impl IntoElement {
    div()
      .w_full()
      .when(col_ix == 0, Styled::pl_2)
      .children(self.columns.get(col_ix).map(|column| column.name))
  }

  fn perform_sort(
    &mut self,
    col_ix: usize,
    sort: ColumnSort,
    _window: &mut Window,
    cx: &mut Context<'_, TableState<Self>>,
  ) {
    self.sort = match sort {
      ColumnSort::Ascending => Some((col_ix, true)),
      ColumnSort::Descending => Some((col_ix, false)),
      ColumnSort::Default => None,
    };
    self.apply_sort();
    cx.notify();
  }

  fn render_td(
    &mut self,
    row_ix: usize,
    col_ix: usize,
    _window: &mut Window,
    cx: &mut Context<'_, TableState<Self>>,
  ) -> impl IntoElement {
    let Some((key, cells)) = self.keyed.get(row_ix) else {
      return div().into_any_element();
    };
    let id = SharedString::from(format!("row-{key}"));
    if let Some(cell) = cells.get(col_ix) {
      return render_cell(cell.clone(), col_ix == 0, &id, cx);
    }
    let Some(actions) = self.actions.clone() else {
      return div().into_any_element();
    };
    let key = key.clone();
    h_flex()
      .justify_end()
      .child(
        Button::new(SharedString::from(format!("{id}-actions")))
          .icon(IconName::Ellipsis)
          .ghost()
          .xsmall()
          .tooltip("Actions")
          .dropdown_menu(move |menu, _, cx| action_menu(menu, actions(&key, cx))),
      )
      .into_any_element()
  }

  fn context_menu(
    &mut self,
    row_ix: usize,
    menu: PopupMenu,
    _window: &mut Window,
    cx: &mut Context<'_, TableState<Self>>,
  ) -> PopupMenu {
    match (self.keyed.get(row_ix), &self.actions) {
      (Some((key, _)), Some(actions)) => action_menu(menu, actions(key, cx)),
      _ => menu,
    }
  }

  fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<'_, TableState<Self>>) -> impl IntoElement {
    div()
  }

  fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
    Some(self.keyed.get(row_ix)?.1.get(col_ix)?.label())
  }
}
