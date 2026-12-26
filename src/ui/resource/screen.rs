use std::collections::HashMap;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::{
  ActiveTheme, ElementExt, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex,
  tab::{Tab, TabBar},
  v_flex,
};
use gpui_kit::{
  AnyElement, App, Context, Div, Entity, Focusable, FontWeight, IntoElement, KeyDownEvent, Render, SharedString,
  Subscription, Task, Window, div, prelude::*, px, rems,
};

use super::info::render_sections;
use super::table::{ResourceTable, action_menu, render_status};
use super::{Pane, Resource, message};
use crate::assets::AppIcon;
use crate::keybindings::FocusSearch;
use crate::state::{DetailTab, LoadState, StateChanged, docker_state};
use crate::ui::components::{Tone, render_loading};

/// In the narrowest detail pane.
const TABS_THAT_FIT: usize = 5;

pub struct ResourceScreen<R: Resource> {
  table: Entity<TableState<ResourceTable<R>>>,
  filter: Entity<InputState>,
  split: Entity<ResizableState>,
  selected: Option<R>,
  tab: DetailTab,
  panes: HashMap<(SharedString, DetailTab), Pane>,
  /// Rendered since the last tick, so someone is looking.
  is_visible: bool,
  /// Something changed since this was drawn.
  is_outdated: bool,
  _subscriptions: Vec<Subscription>,
  _clock: Task<()>,
}

impl<R: Resource> ResourceScreen<R> {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let table = cx.new(|cx| {
      TableState::new(ResourceTable::new(), window, cx)
        .col_movable(false)
        .col_selectable(false)
    });
    let filter = cx.new(|cx| InputState::new(window, cx).placeholder(format!("Filter {}", R::NOUN.many)));

    let subscriptions = vec![
      // Ticking a row changes the toolbar.
      cx.observe(&table, |_, _, cx| cx.notify()),
      cx.subscribe_in(&table, window, |this, _, event, _, cx| match event {
        TableEvent::SelectRow(ix) => {
          let row = this.table.read(cx).delegate().rows().get(*ix).cloned();
          this.select(row.as_ref(), cx);
        }
        TableEvent::ClearSelection => this.on_selection_cleared(cx),
        _ => {}
      }),
      cx.subscribe(&filter, |this, filter, event, cx| {
        if matches!(event, InputEvent::Change) {
          let text = filter.read(cx).value();
          this.table.update(cx, |table, _| table.delegate_mut().set_filter(&text));
          this.reload(cx);
        }
      }),
      cx.subscribe(&docker_state(cx), |this, _, event: &StateChanged, cx| {
        // Catching up waits until this is drawn, which it isn't while another
        // page is open.
        if R::is_affected_by(event) {
          this.is_outdated = true;
          cx.notify();
        }
      }),
    ];

    let mut screen = Self {
      table,
      filter,
      split: cx.new(|_| ResizableState::default()),
      selected: None,
      tab: R::TABS[0],
      panes: HashMap::new(),
      is_visible: false,
      is_outdated: false,
      _subscriptions: subscriptions,
      _clock: cx.spawn(async move |this, cx| {
        loop {
          let interval = cx.update(|cx| R::poll_interval(cx));
          cx.background_executor().timer(interval).await;
          let ticked = this.update(cx, |this, cx| {
            if std::mem::take(&mut this.is_visible) {
              R::poll(cx);
              cx.notify();
            }
          });
          if ticked.is_err() {
            break;
          }
        }
      }),
    };
    screen.reload(cx);
    if matches!(R::load_state(cx), LoadState::NotLoaded) {
      R::refresh(cx);
    }
    R::poll(cx);
    screen
  }

  /// Bring rows and selection in line with the current state.
  fn reload(&mut self, cx: &mut Context<'_, Self>) {
    self.is_outdated = false;
    let selected_id = R::selected_id(cx);
    let previous = self.selected.as_ref().map(R::id);
    let previous_status = self.selected.as_ref().and_then(R::status);
    self.selected = selected_id
      .as_ref()
      .and_then(|id| R::all(cx).into_iter().find(|row| row.id() == *id));
    if previous != self.selected.as_ref().map(R::id) {
      self.leave(cx);
      if let Some(row) = self.selected.clone() {
        row.opened(cx);
      }
    } else if let Some(row) = self.selected.clone()
      && row.status() != previous_status
    {
      // What the details said about the old status no longer holds.
      row.opened(cx);
      if row.status().is_some_and(|(_, tone)| tone == Tone::Success) {
        let id = row.id();
        for pane in self.panes.iter().filter(|((of, _), _)| *of == id).map(|(_, pane)| pane) {
          (pane.on_started)(cx);
        }
      }
    }
    if let Some(tab) = self.selected.clone().and_then(|row| row.take_requested_tab(cx)) {
      self.tab = tab;
    }

    let compact = self.selected.is_some();
    self.table.update(cx, |table, cx| {
      table.delegate_mut().reload(cx);
      if table.delegate_mut().set_compact(compact) {
        table.refresh(cx);
      }
      let row = selected_id.and_then(|id| table.delegate().rows().iter().position(|row| row.id() == id));
      if row != table.selected_row() {
        match row {
          Some(ix) => table.set_selected_row(ix, cx),
          None => table.clear_selection(cx),
        }
      }
      cx.notify();
    });
    cx.notify();
  }

  fn select(&mut self, row: Option<&R>, cx: &mut Context<'_, Self>) {
    let id = row.map(R::id);
    // Reloading re-selects the same row; only a change is a choice.
    if id == self.selected.as_ref().map(R::id) {
      return;
    }
    R::select(row, cx);
    self.reload(cx);
  }

  /// Escape clears the table's selection, but so does filtering the selected
  /// row out of view, which should leave its details open.
  fn on_selection_cleared(&mut self, cx: &mut Context<'_, Self>) {
    let Some(id) = self.selected.as_ref().map(R::id) else {
      return;
    };
    if self.table.read(cx).delegate().rows().iter().any(|row| row.id() == id) {
      self.close_detail(cx);
    }
  }

  fn close_detail(&mut self, cx: &mut Context<'_, Self>) {
    R::select(None, cx);
    self.reload(cx);
  }

  /// Forget the panes of a resource nobody is looking at, keeping edits.
  fn leave(&mut self, cx: &App) {
    self.tab = R::TABS[0];
    self.panes.retain(|_, pane| (pane.is_dirty)(cx));
  }

  /// Move from the filter into the list, starting at the first match.
  fn enter_list(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.table.update(cx, |table, cx| {
      if table.delegate().rows().is_empty() {
        return;
      }
      table.focus_handle(cx).focus(window, cx);
      if table.selected_row().is_none() {
        table.set_selected_row(0, cx);
      }
    });
  }

  /// Takes the toolbar's place while rows are ticked.
  fn render_bulk_bar(&self, cx: &mut Context<'_, Self>) -> Option<Div> {
    let ticked = self.table.read(cx).delegate().ticked();
    if ticked.is_empty() {
      return None;
    }
    let ids: Vec<String> = ticked.iter().map(ToString::to_string).collect();
    let table = self.table.clone();
    let clear = move |cx: &mut App| {
      table.update(cx, |table, cx| {
        table.delegate_mut().untick_all();
        cx.notify();
      });
    };
    let clear_after = clear.clone();
    Some(
      h_flex()
        .flex_shrink_0()
        .px_4()
        .py_2()
        .gap_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().list_active)
        .child(
          div()
            .flex_1()
            .text_sm()
            .child(format!("{} selected", R::NOUN.count(ids.len()))),
        )
        .children(R::bulk_actions().into_iter().map(|action| {
          let (ids, clear) = (ids.clone(), clear_after.clone());
          Button::new(action.label)
            .label(action.label)
            .icon(action.icon)
            .small()
            .map(|button| {
              if action.destructive {
                button.danger()
              } else {
                button.outline()
              }
            })
            .on_click(move |_, window, cx| {
              (action.run)(ids.clone(), window, cx);
              // A question may still be cancelled, so keep the ticks for it.
              if !action.destructive {
                clear(cx);
              }
            })
        }))
        .child(
          Button::new("clear-ticks")
            .icon(IconName::Close)
            .ghost()
            .small()
            .tooltip("Clear selection")
            .on_click(move |_, _, cx| clear(cx)),
        ),
    )
  }

  fn render_toolbar(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<R> {
    let delegate = self.table.read(cx).delegate();
    let shown = delegate.rows().len();
    let total = delegate.total();
    let count = if delegate.filter().is_empty() {
      R::NOUN.count(total)
    } else {
      format!("{shown} of {}", R::NOUN.count(total))
    };
    let count = match R::collection_note(cx) {
      Some(note) if total > 0 => format!("{count} · {note}"),
      _ => count,
    };
    let actions = R::collection_actions();
    h_flex()
      .flex_shrink_0()
      .px_4()
      .py_2()
      .gap_3()
      .border_b_1()
      .border_color(cx.theme().border)
      .child(
        div()
          .w(rems(18.))
          .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "down" | "enter") {
              this.enter_list(window, cx);
            }
          }))
          .child(
            Input::new(&self.filter)
              .small()
              .cleanable(true)
              .prefix(Icon::new(IconName::Search).small()),
          ),
      )
      .child(
        div()
          .flex_1()
          .min_w_0()
          .truncate()
          .text_sm()
          .text_color(cx.theme().muted_foreground)
          .child(count),
      )
      .child(
        Button::new("refresh")
          .icon(Icon::new(AppIcon::Refresh))
          .ghost()
          .small()
          .tooltip("Refresh")
          .on_click(|_, _, cx| R::refresh(cx)),
      )
      .when_some(R::CREATE, |el, create| {
        el.child(
          Button::new("create")
            .label(create.label)
            .icon(Icon::new(AppIcon::Plus))
            .small()
            .on_click(move |_, window, cx| (create.open)(window, cx)),
        )
      })
      .when(!actions.is_empty(), |el| {
        el.child(
          Button::new("collection-actions")
            .icon(IconName::Ellipsis)
            .ghost()
            .small()
            .tooltip(format!("More for {}", R::NOUN.many))
            .dropdown_menu(move |menu, _, _| action_menu(menu, actions.clone())),
        )
      })
  }

  fn render_list(&self, cx: &mut Context<'_, Self>) -> AnyElement {
    let delegate = self.table.read(cx).delegate();
    let (total, shown, filter) = (delegate.total(), delegate.rows().len(), delegate.filter().to_string());
    match R::load_state(cx) {
      LoadState::NotLoaded | LoadState::Loading => render_loading(R::NOUN.many, cx).into_any_element(),
      // Rows already on screen are worth more than an error page.
      LoadState::Error(err) if total == 0 => R::render_failure(&err, cx),
      _ if total == 0 => R::render_empty(cx).unwrap_or_else(|| {
        message(
          Icon::new(R::ICON),
          format!("No {}", R::NOUN.many),
          format!("New {} appear here as soon as they exist.", R::NOUN.many),
          cx,
        )
        .into_any_element()
      }),
      _ if shown == 0 => message(
        Icon::new(AppIcon::Search),
        "No matches",
        format!("No {} match “{filter}”.", R::NOUN.many),
        cx,
      )
      .into_any_element(),
      _ => {
        let table = self.table.clone();
        div()
          .size_full()
          .on_prepaint(move |bounds, _, cx| {
            table.update(cx, |table, cx| {
              if table.delegate_mut().set_available(bounds.size.width) {
                table.refresh(cx);
                cx.notify();
              }
            });
          })
          .child(
            DataTable::new(&self.table)
              .bordered(false)
              .stripe(false)
              .accessibility_label(R::NOUN.many),
          )
          .into_any_element()
      }
    }
  }

  fn render_detail(&mut self, row: &R, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement + use<R> {
    let actions = row.actions(cx);
    let prominent = actions.iter().filter(|action| action.prominent).cloned();
    let header = h_flex()
      .flex_shrink_0()
      .gap_2()
      .px_4()
      .pt_3()
      .pb_2()
      .child(
        div()
          .flex_1()
          .min_w_0()
          .truncate()
          .font_weight(FontWeight::SEMIBOLD)
          .child(row.title()),
      )
      .when_some(row.status(), |el, (label, tone)| {
        el.child(div().text_sm().child(render_status(label, tone, cx)))
      })
      .children(prominent.map(|action| {
        Button::new(action.label.clone())
          .icon(action.icon.clone())
          .ghost()
          .small()
          .tooltip(action.label.clone())
          .on_click(move |_, window, cx| action.run(window, cx))
      }))
      .child(
        Button::new("detail-actions")
          .icon(IconName::Ellipsis)
          .ghost()
          .small()
          .tooltip("More actions")
          .dropdown_menu(move |menu, _, _| action_menu(menu, actions.clone())),
      )
      .child(
        Button::new("detail-close")
          .icon(IconName::Close)
          .ghost()
          .small()
          .tooltip("Close")
          .on_click(cx.listener(|this, _, _, cx| this.close_detail(cx))),
      );

    let available = row.tabs();
    if !available.contains(&self.tab) {
      self.tab = available[0];
    }
    let selected_ix = available.iter().position(|tab| *tab == self.tab).unwrap_or(0);
    let tabs = TabBar::new("detail-tabs")
      .underline()
      .small()
      .px_4()
      // The kit shows its arrow even where every tab fits.
      .menu(available.len() > TABS_THAT_FIT)
      .selected_index(selected_ix)
      .children(available.iter().map(|tab| Tab::new().label(tab.label())))
      .on_click(cx.listener(move |this, ix: &usize, _, cx| {
        this.tab = available.get(*ix).copied().unwrap_or_default();
        cx.notify();
      }));

    let body = if self.tab == DetailTab::Info {
      render_sections(&row.id(), row.sections(cx), window, cx).into_any_element()
    } else {
      let key = (row.id(), self.tab);
      if !self.panes.contains_key(&key)
        && let Some(pane) = row.pane(self.tab, window, cx)
      {
        self.panes.insert(key.clone(), pane);
      }
      match self.panes.get(&key) {
        Some(pane) => pane.view.clone().into_any_element(),
        None => div().into_any_element(),
      }
    };

    v_flex()
      .size_full()
      .child(header)
      .child(tabs)
      .child(div().flex_1().min_h_0().child(body))
  }
}

impl<R: Resource> Render for ResourceScreen<R> {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    if self.is_outdated {
      self.reload(cx);
    }
    self.is_visible = true;
    let toolbar = match self.render_bulk_bar(cx) {
      Some(bar) => bar.into_any_element(),
      None => self.render_toolbar(cx).into_any_element(),
    };
    let list = self.render_list(cx);
    let detail = self
      .selected
      .clone()
      .map(|row| self.render_detail(&row, window, cx).into_any_element());

    let body = match detail {
      None => div().size_full().child(list).into_any_element(),
      Some(detail) => h_resizable("resource-split")
        .with_state(&self.split)
        .child(
          resizable_panel()
            .size(px(460.))
            .size_range(px(280.)..px(1200.))
            .child(list),
        )
        .child(resizable_panel().size_range(px(360.)..px(2400.)).child(detail))
        .into_any_element(),
    };

    v_flex()
      .id("resource-screen")
      .size_full()
      .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
        this.filter.update(cx, |filter, cx| filter.focus(window, cx));
      }))
      .child(toolbar)
      .child(div().flex_1().min_h_0().child(body))
  }
}

#[cfg(test)]
mod tests {
  use std::cell::RefCell;

  use gpui_kit::{TestAppContext, VisualTestContext};

  use super::*;
  use crate::ui::components::Tone;
  use crate::ui::resource::{Action, Cell, ColumnSpec, Noun, Section};

  thread_local! {
    static ROWS: RefCell<Vec<Item>> = const { RefCell::new(Vec::new()) };
    static SELECTED: RefCell<Option<SharedString>> = const { RefCell::new(None) };
  }

  #[derive(Clone)]
  struct Item {
    name: &'static str,
    size: i64,
  }

  impl Resource for Item {
    const NOUN: Noun = Noun {
      one: "item",
      many: "items",
    };
    const ICON: AppIcon = AppIcon::Volume;
    const COLUMNS: &'static [ColumnSpec] = &[
      ColumnSpec::new("name", "Name", 200.),
      ColumnSpec::new("size", "Size", 80.).secondary(),
    ];
    const TABS: &'static [DetailTab] = &[DetailTab::Info];

    fn id(&self) -> SharedString {
      self.name.into()
    }
    fn title(&self) -> SharedString {
      self.name.into()
    }
    fn cell(&self, column: &'static str, _: &App) -> Cell {
      match column {
        "size" => Cell::Ranked(format!("{} B", self.size).into(), self.size),
        _ => Cell::Name(self.name.into()),
      }
    }
    fn status(&self) -> Option<(SharedString, Tone)> {
      None
    }
    fn sections(&self, _: &App) -> Vec<Section> {
      Vec::new()
    }
    fn actions(&self, _: &App) -> Vec<Action> {
      Vec::new()
    }
    fn pane(&self, _: DetailTab, _: &mut Window, _: &mut App) -> Option<Pane> {
      None
    }
    fn all(_: &App) -> Vec<Self> {
      ROWS.with_borrow(Clone::clone)
    }
    fn load_state(_: &App) -> LoadState {
      LoadState::Loaded
    }
    fn refresh(_: &mut App) {}
    fn selected_id(_: &App) -> Option<SharedString> {
      SELECTED.with_borrow(Clone::clone)
    }
    fn select(selected: Option<&Self>, _: &mut App) {
      SELECTED.set(selected.map(Self::id));
    }
    fn is_affected_by(_: &StateChanged) -> bool {
      true
    }
    fn take_requested_tab(&self, _: &mut App) -> Option<DetailTab> {
      None
    }
  }

  fn open(rows: &[(&'static str, i64)], cx: &mut TestAppContext) -> (Entity<ResourceScreen<Item>>, VisualTestContext) {
    ROWS.set(rows.iter().map(|(name, size)| Item { name, size: *size }).collect());
    SELECTED.set(None);
    cx.update(|cx| {
      gpui_kit::init(cx);
      crate::state::init_docker_state(cx);
    });
    let (screen, cx) = cx.add_window_view(ResourceScreen::<Item>::new);
    cx.run_until_parked();
    (screen, cx.clone())
  }

  fn shown(screen: &Entity<ResourceScreen<Item>>, cx: &mut VisualTestContext) -> Vec<&'static str> {
    screen.read_with(cx, |screen, cx| {
      let rows = screen.table.read(cx).delegate().rows();
      rows.iter().map(|row| row.name).collect()
    })
  }

  fn select_row(screen: &Entity<ResourceScreen<Item>>, ix: usize, cx: &mut VisualTestContext) {
    screen.update(cx, |screen, cx| {
      screen.table.update(cx, |table, cx| table.set_selected_row(ix, cx));
    });
    cx.run_until_parked();
  }

  fn set_filter(screen: &Entity<ResourceScreen<Item>>, text: &'static str, cx: &mut VisualTestContext) {
    let filter = screen.read_with(cx, |screen, _| screen.filter.clone());
    cx.update(|window, cx| filter.update(cx, |filter, cx| filter.focus(window, cx)));
    cx.simulate_input(text);
    cx.run_until_parked();
  }

  #[gpui_kit::test]
  fn filtering_matches_every_word_in_any_column(cx: &mut TestAppContext) {
    let (screen, mut cx) = open(&[("web-cache", 10), ("web-data", 25), ("logs", 25)], cx);
    set_filter(&screen, "WEB 25", &mut cx);
    assert_eq!(shown(&screen, &mut cx), ["web-data"]);
  }

  #[gpui_kit::test]
  fn selection_follows_the_resource_when_the_list_changes(cx: &mut TestAppContext) {
    let (screen, mut cx) = open(&[("a", 1), ("b", 2)], cx);
    select_row(&screen, 1, &mut cx);
    assert_eq!(SELECTED.with_borrow(Clone::clone).as_deref(), Some("b"));

    ROWS.with_borrow_mut(|rows| rows.insert(0, Item { name: "0", size: 0 }));
    screen.update(&mut cx, ResourceScreen::reload);
    cx.run_until_parked();
    screen.read_with(&cx, |screen, cx| {
      assert_eq!(screen.table.read(cx).selected_row(), Some(2));
      assert_eq!(screen.selected.as_ref().map(|row| row.name), Some("b"));
    });
  }

  #[gpui_kit::test]
  fn down_moves_from_the_filter_into_the_matches(cx: &mut TestAppContext) {
    let (screen, mut cx) = open(&[("alpha", 1), ("beta", 2)], cx);
    set_filter(&screen, "beta", &mut cx);
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    assert_eq!(SELECTED.with_borrow(Clone::clone).as_deref(), Some("beta"));
  }

  #[gpui_kit::test]
  fn details_stay_open_when_a_filter_hides_the_row(cx: &mut TestAppContext) {
    let (screen, mut cx) = open(&[("alpha", 1), ("beta", 2)], cx);
    select_row(&screen, 0, &mut cx);
    set_filter(&screen, "beta", &mut cx);
    assert_eq!(shown(&screen, &mut cx), ["beta"]);
    screen.read_with(&cx, |screen, _| {
      assert_eq!(screen.selected.as_ref().map(|row| row.name), Some("alpha"));
    });
  }

  #[gpui_kit::test]
  fn details_close_when_the_resource_is_deleted(cx: &mut TestAppContext) {
    let (screen, mut cx) = open(&[("a", 1), ("b", 2)], cx);
    select_row(&screen, 0, &mut cx);
    ROWS.with_borrow_mut(|rows| rows.retain(|row| row.name != "a"));
    screen.update(&mut cx, ResourceScreen::reload);
    cx.run_until_parked();
    screen.read_with(&cx, |screen, _| assert!(screen.selected.is_none()));
  }
}
