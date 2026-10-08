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
use crate::kubernetes::IngressInfo;
use crate::services;
use crate::state::{DockerState, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{
  PAGE_INSET, ResourceRow, Tone, empty_state, icon_tile, link_chip, meta_chip, meta_line, render_k8s_error,
  render_loading, search_bar, toolbar_button,
};

const MAX_HOST_CHIPS: usize = 2;

pub enum IngressListEvent {
  Selected(IngressInfo),
}

pub struct IngressListDelegate {
  docker_state: Entity<DockerState>,
  search_query: String,
}

impl IngressListDelegate {
  fn items(&self, cx: &App) -> Vec<IngressInfo> {
    let state = self.docker_state.read(cx);
    if state.selected_namespace == "all" {
      state.ingresses.clone()
    } else {
      state
        .ingresses
        .iter()
        .filter(|i| i.namespace == state.selected_namespace)
        .cloned()
        .collect()
    }
  }

  fn filtered(&self, cx: &App) -> Vec<IngressInfo> {
    let items = self.items(cx);
    if self.search_query.is_empty() {
      return items;
    }
    let q = self.search_query.to_lowercase();
    items
      .into_iter()
      .filter(|i| i.name.to_lowercase().contains(&q) || i.namespace.to_lowercase().contains(&q))
      .collect()
  }

  pub fn set_search_query(&mut self, query: String) {
    self.search_query = query;
  }
}

impl ListDelegate for IngressListDelegate {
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
    let i = items.get(ix.row)?;

    let global_selection = &self.docker_state.read(cx).selection;
    let is_selected = matches!(global_selection, Selection::Ingress { name, namespace } if *name == i.name && *namespace == i.namespace);
    let name_clone = i.name.clone();
    let ns_clone = i.namespace.clone();
    let pin_favorite = crate::state::FavoriteRef::Ingress {
      name: i.name.clone(),
      namespace: i.namespace.clone(),
    };
    let pinned = services::is_favorite(&pin_favorite, cx);

    let row = SharedString::from(format!("ing-{}-{}", i.namespace, i.name));

    let menu_button = Button::new(SharedString::from(format!("{row}-menu")))
      .icon(IconName::Ellipsis)
      .ghost()
      .xsmall()
      .dropdown_menu(move |menu, _window, _cx| {
        let name = name_clone.clone();
        let ns = ns_clone.clone();
        menu
          .item(PopupMenuItem::new("View YAML").icon(IconName::File).on_click({
            let name = name.clone();
            let ns = ns.clone();
            move |_, _, cx| {
              services::open_ingress_yaml(name.clone(), ns.clone(), cx);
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
          )
          .separator()
          .item(PopupMenuItem::new("Delete").icon(Icon::new(AppIcon::Trash)).on_click({
            let name = name.clone();
            let ns = ns.clone();
            move |_, _, cx| {
              services::delete_ingress(name.clone(), ns.clone(), cx);
            }
          }))
      });

    let mut row_el = ResourceRow::new(i.name.clone())
      .leading(icon_tile(Icon::new(AppIcon::Service), Tone::Accent, cx))
      .meta(meta_line(
        [i.namespace.clone(), i.addresses.join(", "), i.age.clone()],
        cx,
      ));
    if let Some(class) = &i.class_name {
      row_el = row_el.title_suffix(meta_chip(class.clone(), cx));
    }
    for (n, host) in i.hosts.iter().enumerate().take(MAX_HOST_CHIPS) {
      // Wildcard hosts are patterns, not addresses a browser can open.
      row_el = if host.contains('*') {
        row_el.title_suffix(meta_chip(host.clone(), cx))
      } else {
        row_el.title_suffix(link_chip(
          SharedString::from(format!("{row}-host-{n}")),
          host.clone(),
          format!("http://{host}"),
          cx,
        ))
      };
    }
    if i.hosts.len() > MAX_HOST_CHIPS {
      row_el = row_el.title_suffix(meta_chip(format!("+{}", i.hosts.len() - MAX_HOST_CHIPS), cx));
    }
    let row_el = row_el.trailing(menu_button);

    let item = ListItem::new(row)
      .px(px(8.))
      .py(px(2.))
      .rounded(px(8.))
      .selected(is_selected)
      .child(row_el);

    Some(item)
  }

  fn set_selected_index(&mut self, _ix: Option<IndexPath>, _w: &mut Window, cx: &mut Context<'_, ListState<Self>>) {
    cx.notify();
  }
}

pub struct IngressList {
  docker_state: Entity<DockerState>,
  list_state: Entity<ListState<IngressListDelegate>>,
  search_input: Option<Entity<InputState>>,
  search_visible: bool,
  search_query: String,
}

impl IngressList {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    let delegate = IngressListDelegate {
      docker_state: docker_state.clone(),
      search_query: String::new(),
    };
    let list_state = cx.new(|cx| ListState::new(delegate, window, cx));

    cx.subscribe(&list_state, |_this, state, event: &ListEvent, cx| match event {
      ListEvent::Select(ix) | ListEvent::Confirm(ix) => {
        let delegate = state.read(cx).delegate();
        let filtered = delegate.filtered(cx);
        if let Some(i) = filtered.get(ix.row) {
          cx.emit(IngressListEvent::Selected(i.clone()));
        }
      }
      ListEvent::Cancel => {}
    })
    .detach();

    cx.subscribe(&docker_state, |this, _state, event: &StateChanged, cx| {
      if matches!(
        event,
        StateChanged::IngressesUpdated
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
      let input_state = cx.new(|cx| InputState::new(window, cx).placeholder("Search ingresses..."));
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
      Icon::new(AppIcon::Service),
      "No Ingresses",
      "Ingresses in the selected namespace show up here.",
      Vec::new(),
      cx,
    )
  }

  fn render_no_results(&self, cx: &mut Context<'_, Self>) -> gpui::Div {
    empty_state(
      Icon::new(AppIcon::Search),
      "No matches",
      format!("No Ingresses match \"{}\".", self.search_query),
      Vec::new(),
      cx,
    )
  }
}

impl gpui::EventEmitter<IngressListEvent> for IngressList {}

impl Render for IngressList {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let state = self.docker_state.read(cx);
    let total_count = state.ingresses.len();
    let load_state = state.ingresses_state.clone();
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
              .child("Ingresses"),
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
            toolbar_button("ing-refresh", Icon::new(AppIcon::Refresh), "Refresh", false)
              .on_click(|_, _, cx| services::refresh_ingresses(cx)),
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
      LoadState::NotLoaded | LoadState::Loading => render_loading("ingresses", cx),
      LoadState::Error(e) => render_k8s_error(
        "ingresses",
        &e.clone(),
        |_ev, _w, cx| services::refresh_ingresses(cx),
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
          .id("ingresses-list-scroll")
          .flex_1()
          .min_h_0()
          .overflow_hidden()
          .child(content),
      )
  }
}
