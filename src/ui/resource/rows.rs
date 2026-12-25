use gpui_kit::component::ElementExt;
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableState};
use gpui_kit::{App, Context, Entity, IntoElement, Pixels, SharedString, Styled, Window, div, prelude::*, px};

use super::table::render_cell;
use super::{Cell, ColumnSpec};

/// A sortable table of values that are read rather than acted on, for use
/// inside a pane.
pub struct RowTable {
  label: &'static str,
  table: Entity<TableState<Rows>>,
}

impl RowTable {
  pub fn new(label: &'static str, columns: &'static [ColumnSpec], window: &mut Window, cx: &mut App) -> Self {
    let rows = Rows {
      columns,
      cells: Vec::new(),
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

  /// Each row has one cell per column, in the same order.
  pub fn set_rows(&self, rows: Vec<Vec<Cell>>, cx: &mut App) {
    self.table.update(cx, |table, cx| {
      let delegate = table.delegate_mut();
      delegate.cells = rows;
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
  cells: Vec<Vec<Cell>>,
  sort: Option<(usize, bool)>,
  available: Pixels,
}

impl Rows {
  fn apply_sort(&mut self) {
    if let Some((column, ascending)) = self.sort {
      self.cells.sort_by(|a, b| {
        let order = a[column].cmp(&b[column]);
        if ascending { order } else { order.reverse() }
      });
    }
  }
}

impl TableDelegate for Rows {
  fn columns_count(&self, _cx: &App) -> usize {
    self.columns.len()
  }

  fn rows_count(&self, _cx: &App) -> usize {
    self.cells.len()
  }

  fn column(&self, col_ix: usize, _cx: &App) -> Column {
    let spec = &self.columns[col_ix];
    // The first column takes whatever width the others leave.
    let width = if col_ix == 0 {
      let others: f32 = self.columns.iter().skip(1).map(|column| column.width).sum();
      px(spec.width).max(self.available - px(others))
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
      .child(self.columns[col_ix].name)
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
    let cell = self.cells[row_ix][col_ix].clone();
    render_cell(cell, col_ix == 0, &SharedString::from(format!("row-{row_ix}")), cx)
  }

  fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<'_, TableState<Self>>) -> impl IntoElement {
    div()
  }

  fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
    Some(self.cells.get(row_ix)?.get(col_ix)?.label())
  }
}
