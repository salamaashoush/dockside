use gpui::{App, Context, Entity, FontWeight, Render, SharedString, Styled, Window, div, prelude::*, px};
use gpui_component::{
  Icon, IconName, IndexPath, Sizable,
  button::{Button, ButtonVariants},
  h_flex,
  input::{Input, InputState},
  list::{List, ListDelegate, ListEvent, ListItem, ListState},
  menu::{DropdownMenu, PopupMenuItem},
  theme::ActiveTheme,
  v_flex,
};

use crate::assets::AppIcon;
use crate::kubernetes::StatefulSetInfo;
use crate::services;
use crate::state::{DockerState, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{
  PAGE_INSET, ResourceRow, Tone, empty_state, icon_tile, meta_line, render_k8s_error, render_loading, row_action,
  search_bar, status_badge, toolbar_button,
};

fn replica_tone(ready: i32, desired: i32) -> Tone {
  if desired == 0 {
    Tone::Neutral
  } else if ready >= desired {
    Tone::Success
  } else if ready > 0 {
    Tone::Warning
  } else {
    Tone::Danger
  }
}

pub enum StatefulSetListEvent {
  Selected(StatefulSetInfo),
}

pub struct StatefulSetListDelegate {
  docker_state: Entity<DockerState>,
  search_query: String,
}

impl StatefulSetListDelegate {
  fn items(&self, cx: &App) -> Vec<StatefulSetInfo> {
    let state = self.docker_state.read(cx);
    if state.selected_namespace == "all" {
      state.statefulsets.clone()
    } else {
      state
        .statefulsets
        .iter()
        .filter(|s| s.namespace == state.selected_namespace)
        .cloned()
        .collect()
    }
  }

  fn filtered(&self, cx: &App) -> Vec<StatefulSetInfo> {
    let items = self.items(cx);
    if self.search_query.is_empty() {
      return items;
    }
    let q = self.search_query.to_lowercase();
    items
      .into_iter()
      .filter(|s| s.name.to_lowercase().contains(&q) || s.namespace.to_lowercase().contains(&q))
      .collect()
  }

  pub fn set_search_query(&mut self, query: String) {
    self.search_query = query;
  }
}

impl ListDelegate for StatefulSetListDelegate {
  type Item = ListItem;

  fn items_count(&self, _section: usize, cx: &App) -> usize {
    self.filtered(cx).len()
  }

  fn render_item(
    &mut self,
    ix: IndexPath,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<Self::Item> {
    let items = self.filtered(cx);
    let s = items.get(ix.row)?;

    let global_selection = &self.docker_state.read(cx).selection;
    let is_selected = matches!(global_selection, Selection::StatefulSet { name, namespace } if *name == s.name && *namespace == s.namespace);
    let name_clone = s.name.clone();
    let ns_clone = s.namespace.clone();
    let pin_favorite = crate::state::FavoriteRef::StatefulSet {
      name: s.name.clone(),
      namespace: s.namespace.clone(),
    };
    let pinned = services::is_favorite(&pin_favorite, cx);

    let is_system = matches!(s.namespace.as_str(), "kube-system" | "kube-public" | "kube-node-lease");

    let tone = replica_tone(s.ready_replicas, s.replicas);
    let current_replicas = s.replicas;
    let row = SharedString::from(format!("sts-{}-{}", s.namespace, s.name));

    let menu_button = Button::new(SharedString::from(format!("{row}-menu")))
      .icon(IconName::Ellipsis)
      .ghost()
      .xsmall()
      .dropdown_menu(move |menu, _window, _cx| {
        let name = name_clone.clone();
        let ns = ns_clone.clone();
        let mut menu = menu
          .item(
            PopupMenuItem::new(format!("Scale to {}", current_replicas + 1)).on_click({
              let name = name.clone();
              let ns = ns.clone();
              move |_, _, cx| {
                services::scale_statefulset(name.clone(), ns.clone(), current_replicas + 1, cx);
              }
            }),
          )
          .item(
            PopupMenuItem::new(format!("Scale to {}", (current_replicas - 1).max(0))).on_click({
              let name = name.clone();
              let ns = ns.clone();
              move |_, _, cx| {
                services::scale_statefulset(name.clone(), ns.clone(), (current_replicas - 1).max(0), cx);
              }
            }),
          )
          .item(
            PopupMenuItem::new("Rolling Restart")
              .icon(Icon::new(AppIcon::Restart))
              .on_click({
                let name = name.clone();
                let ns = ns.clone();
                move |_, _, cx| {
                  services::rollout_restart_statefulset(name.clone(), ns.clone(), cx);
                }
              }),
          )
          .separator()
          .item(PopupMenuItem::new("View YAML").icon(IconName::File).on_click({
            let name = name.clone();
            let ns = ns.clone();
            move |_, _, cx| {
              services::open_statefulset_yaml(name.clone(), ns.clone(), cx);
            }
          }))
          .separator()
          .item(
            PopupMenuItem::new(if pinned {
              "Unpin from Dashboard"
            } else {
              "Pin to Dashboard"
            })
            .icon(IconName::Star)
            .on_click({
              let pin = pin_favorite.clone();
              move |_, _, cx| {
                services::toggle_favorite(pin.clone(), cx);
              }
            }),
          );

        if !is_system {
          menu = menu
            .separator()
            .item(PopupMenuItem::new("Delete").icon(Icon::new(AppIcon::Trash)).on_click({
              let name = name.clone();
              let ns = ns.clone();
              move |_, _, cx| {
                services::delete_statefulset(name.clone(), ns.clone(), cx);
              }
            }));
        }

        menu
      });

    let restart_action = {
      let name = s.name.clone();
      let ns = s.namespace.clone();
      row_action(
        SharedString::from(format!("{row}-restart")),
        Icon::new(AppIcon::Restart),
        "Rolling restart",
      )
      .on_click(move |_, _, cx| {
        cx.stop_propagation();
        services::rollout_restart_statefulset(name.clone(), ns.clone(), cx);
      })
    };

    let row_el = ResourceRow::new(s.name.clone())
      .leading(icon_tile(Icon::new(AppIcon::Deployment), tone, cx))
      .meta(meta_line([s.namespace.clone(), s.images.join(", "), s.age.clone()], cx))
      .trailing(status_badge(s.ready_display(), tone, cx))
      .trailing(restart_action)
      .trailing(menu_button);

    let item = ListItem::new(row)
      .px(px(8.))
      .py(px(2.))
      .rounded(px(8.))
      .selected(is_selected)
      .child(row_el);

    Some(item)
  }

  fn set_selected_index(
    &mut self,
    _ix: Option<IndexPath>,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) {
    cx.notify();
  }
}

pub struct StatefulSetList {
  docker_state: Entity<DockerState>,
  list_state: Entity<ListState<StatefulSetListDelegate>>,
  search_input: Option<Entity<InputState>>,
  search_visible: bool,
  search_query: String,
}

impl StatefulSetList {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    let delegate = StatefulSetListDelegate {
      docker_state: docker_state.clone(),
      search_query: String::new(),
    };
    let list_state = cx.new(|cx| ListState::new(delegate, window, cx));

    cx.subscribe(&list_state, |_this, state, event: &ListEvent, cx| match event {
      ListEvent::Select(ix) | ListEvent::Confirm(ix) => {
        let delegate = state.read(cx).delegate();
        let filtered = delegate.filtered(cx);
        if let Some(s) = filtered.get(ix.row) {
          cx.emit(StatefulSetListEvent::Selected(s.clone()));
        }
      }
      ListEvent::Cancel => {}
    })
    .detach();

    cx.subscribe(&docker_state, |this, _state, event: &StateChanged, cx| {
      if matches!(
        event,
        StateChanged::StatefulSetsUpdated
          | StateChanged::NamespacesUpdated
          | StateChanged::MachinesUpdated
          | StateChanged::SelectionChanged
      ) {
        this.list_state.update(cx, |_state, cx| cx.notify());
        cx.notify();
      }
    })
    .detach();

    Self {
      docker_state,
      list_state,
      search_input: None,
      search_visible: false,
      search_query: String::new(),
    }
  }

  fn ensure_search_input(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    if self.search_input.is_none() {
      let input_state = cx.new(|cx| InputState::new(window, cx).placeholder("Search statefulsets..."));
      self.search_input = Some(input_state);
    }
  }

  fn sync_search_query(&mut self, cx: &mut Context<'_, Self>) {
    if let Some(input) = &self.search_input {
      let current_text = input.read(cx).text().to_string();
      if current_text != self.search_query {
        current_text.clone_into(&mut self.search_query);
        self.list_state.update(cx, |state, cx| {
          state.delegate_mut().set_search_query(current_text);
          cx.notify();
        });
      }
    }
  }

  fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.search_visible = !self.search_visible;
    if self.search_visible {
      self.ensure_search_input(window, cx);
    } else {
      self.search_query.clear();
      self.search_input = None;
      self.list_state.update(cx, |state, cx| {
        state.delegate_mut().set_search_query(String::new());
        cx.notify();
      });
    }
    cx.notify();
  }

  fn render_empty(cx: &mut Context<'_, Self>) -> gpui::Div {
    empty_state(
      Icon::new(AppIcon::Deployment),
      "No StatefulSets",
      "StatefulSets in the selected namespace show up here.",
      Vec::new(),
      cx,
    )
  }

  fn render_no_results(&self, cx: &mut Context<'_, Self>) -> gpui::Div {
    empty_state(
      Icon::new(AppIcon::Search),
      "No matches",
      format!("No StatefulSets match \"{}\".", self.search_query),
      Vec::new(),
      cx,
    )
  }
}

impl gpui::EventEmitter<StatefulSetListEvent> for StatefulSetList {}

impl Render for StatefulSetList {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let state = self.docker_state.read(cx);
    let total_count = state.statefulsets.len();
    let load_state = state.statefulsets_state.clone();
    let filtered_count = self.list_state.read(cx).delegate().filtered(cx).len();
    let is_filtering = !self.search_query.is_empty();
    let empty = filtered_count == 0;

    let subtitle = match &load_state {
      LoadState::NotLoaded | LoadState::Loading => "Loading...".to_string(),
      LoadState::Error(_) => "Error loading".to_string(),
      LoadState::Loaded => {
        if is_filtering {
          format!("{filtered_count} of {total_count}")
        } else {
          format!("{total_count} total")
        }
      }
    };

    let colors = cx.theme().colors;
    let search_visible = self.search_visible;
    if search_visible {
      self.ensure_search_input(window, cx);
      self.sync_search_query(cx);
    }

    let toolbar = h_flex()
      .h(px(44.))
      .w_full()
      .flex_shrink_0()
      .px(px(PAGE_INSET))
      .gap(px(12.))
      .items_center()
      .justify_between()
      .border_b_1()
      .border_color(colors.border)
      .child(
        v_flex()
          .min_w_0()
          .child(
            div()
              .text_sm()
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(colors.foreground)
              .truncate()
              .child("StatefulSets"),
          )
          .child(
            div()
              .text_xs()
              .text_color(colors.muted_foreground)
              .truncate()
              .child(subtitle),
          ),
      )
      .child(
        h_flex()
          .flex_shrink_0()
          .gap(px(4.))
          .items_center()
          .child(
            toolbar_button("search", Icon::new(AppIcon::Search), "Search", search_visible)
              .on_click(cx.listener(|this, _ev, window, cx| this.toggle_search(window, cx))),
          )
          .child(
            toolbar_button("ss-refresh", Icon::new(AppIcon::Refresh), "Refresh", false)
              .on_click(|_, _, cx| services::refresh_statefulsets(cx)),
          ),
      );

    let search_bar = search_visible.then(|| {
      let clear = (!self.search_query.is_empty()).then(|| {
        Button::new("clear-search")
          .icon(IconName::Close)
          .ghost()
          .xsmall()
          .on_click(cx.listener(|this, _ev, window, cx| this.toggle_search(window, cx)))
      });
      let input = self
        .search_input
        .clone()
        .map(|input| Input::new(&input).small().appearance(false).w_full());
      search_bar(div().children(input), clear, cx)
    });

    let content: gpui::Div = match &load_state {
      LoadState::NotLoaded | LoadState::Loading => render_loading("statefulsets", cx),
      LoadState::Error(e) => render_k8s_error(
        "statefulsets",
        &e.clone(),
        |_ev, _w, cx| services::refresh_statefulsets(cx),
        cx,
      ),
      LoadState::Loaded => {
        if empty && is_filtering {
          self.render_no_results(cx)
        } else if empty {
          Self::render_empty(cx)
        } else {
          div()
            .size_full()
            .px(px(8.))
            .py(px(4.))
            .child(List::new(&self.list_state))
        }
      }
    };

    div()
      .size_full()
      .flex()
      .flex_col()
      .overflow_hidden()
      .child(toolbar)
      .children(search_bar)
      .child(
        div()
          .id("statefulset-list-scroll")
          .flex_1()
          .min_h_0()
          .overflow_hidden()
          .child(content),
      )
  }
}
