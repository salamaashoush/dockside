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
use crate::kubernetes::NodeInfo;
use crate::services;
use crate::state::{DockerState, FavoriteRef, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{
  PAGE_INSET, ResourceRow, Tone, empty_state, icon_tile, meta_chip, meta_line, render_k8s_error, render_loading,
  search_bar, status_badge, toolbar_button,
};

pub enum NodeListEvent {
  Selected(NodeInfo),
}

pub struct NodeListDelegate {
  docker_state: Entity<DockerState>,
  search_query: String,
}

impl NodeListDelegate {
  fn filtered_nodes(&self, cx: &App) -> Vec<NodeInfo> {
    let nodes = self.docker_state.read(cx).nodes.clone();
    if self.search_query.is_empty() {
      return nodes;
    }
    let q = self.search_query.to_lowercase();
    nodes
      .into_iter()
      .filter(|n| n.name.to_lowercase().contains(&q) || n.roles.iter().any(|r| r.to_lowercase().contains(&q)))
      .collect()
  }

  pub fn set_search_query(&mut self, query: String) {
    self.search_query = query;
  }
}

impl ListDelegate for NodeListDelegate {
  type Item = ListItem;

  fn items_count(&self, _section: usize, cx: &App) -> usize {
    self.filtered_nodes(cx).len()
  }

  fn render_item(
    &mut self,
    ix: IndexPath,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<Self::Item> {
    let nodes = self.filtered_nodes(cx);
    let node = nodes.get(ix.row)?;

    let global_selection = &self.docker_state.read(cx).selection;
    let is_selected = matches!(global_selection, Selection::Node(name) if *name == node.name);

    let (status, tone) = if node.status != "Ready" {
      (node.status.clone(), Tone::Danger)
    } else if node.unschedulable {
      ("Cordoned".to_string(), Tone::Warning)
    } else {
      (node.status.clone(), Tone::Success)
    };
    let row = SharedString::from(format!("node-{}", node.name));

    let node_name = node.name.clone();
    let unschedulable = node.unschedulable;
    let pin = FavoriteRef::Node {
      name: node.name.clone(),
    };
    let pinned = services::is_favorite(&pin, cx);

    let menu_button = Button::new(SharedString::from(format!("{row}-menu")))
      .icon(IconName::Ellipsis)
      .ghost()
      .xsmall()
      .dropdown_menu(move |menu, _window, _cx| {
        let name = node_name.clone();
        let mut menu = menu;
        if unschedulable {
          menu = menu.item(PopupMenuItem::new("Uncordon").icon(IconName::Check).on_click({
            let name = name.clone();
            move |_, _, cx| services::uncordon_node(name.clone(), cx)
          }));
        } else {
          menu = menu.item(PopupMenuItem::new("Cordon").icon(IconName::CircleX).on_click({
            let name = name.clone();
            move |_, _, cx| services::cordon_node(name.clone(), cx)
          }));
        }
        menu = menu
          .item(PopupMenuItem::new("Drain").icon(Icon::new(AppIcon::Trash)).on_click({
            let name = name.clone();
            move |_, _, cx| services::drain_node(name.clone(), cx)
          }))
          .separator()
          .item(PopupMenuItem::new("View YAML").icon(IconName::File).on_click({
            let name = name.clone();
            move |_, _, cx| services::open_node_yaml(name.clone(), cx)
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
              let pin = pin.clone();
              move |_, _, cx| services::toggle_favorite(pin.clone(), cx)
            }),
          );
        menu
      });

    let mut row_el = ResourceRow::new(node.name.clone())
      .leading(icon_tile(Icon::new(AppIcon::Machine), tone, cx))
      .meta(meta_line(
        [
          node.version.clone(),
          if node.cpu_capacity.is_empty() {
            String::new()
          } else {
            format!("{} CPU", node.cpu_capacity)
          },
          node.mem_capacity.clone(),
          node.age.clone(),
        ],
        cx,
      ));
    if node.roles.is_empty() {
      row_el = row_el.title_suffix(meta_chip("worker", cx));
    }
    for role in &node.roles {
      row_el = row_el.title_suffix(meta_chip(role.clone(), cx));
    }
    let row_el = row_el.trailing(status_badge(status, tone, cx)).trailing(menu_button);

    Some(
      ListItem::new(row)
        .px(px(8.))
        .py(px(2.))
        .rounded(px(8.))
        .selected(is_selected)
        .child(row_el),
    )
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

pub struct NodeList {
  docker_state: Entity<DockerState>,
  list_state: Entity<ListState<NodeListDelegate>>,
  search_input: Option<Entity<InputState>>,
  search_visible: bool,
  search_query: String,
}

impl NodeList {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    let delegate = NodeListDelegate {
      docker_state: docker_state.clone(),
      search_query: String::new(),
    };
    let list_state = cx.new(|cx| ListState::new(delegate, window, cx));

    cx.subscribe(&list_state, |_this, state, event: &ListEvent, cx| match event {
      ListEvent::Select(ix) | ListEvent::Confirm(ix) => {
        let delegate = state.read(cx).delegate();
        let filtered = delegate.filtered_nodes(cx);
        if let Some(node) = filtered.get(ix.row) {
          cx.emit(NodeListEvent::Selected(node.clone()));
        }
      }
      ListEvent::Cancel => {}
    })
    .detach();

    cx.subscribe(&docker_state, |this, _state, event: &StateChanged, cx| {
      if matches!(
        event,
        StateChanged::NodesUpdated | StateChanged::SelectionChanged | StateChanged::KubeContextSwitched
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
      let input_state = cx.new(|cx| InputState::new(window, cx).placeholder("Search nodes..."));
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

  fn render_empty(&self, cx: &mut Context<'_, Self>) -> gpui::Div {
    let k8s_available = self.docker_state.read(cx).k8s_available;
    let (title, description) = if k8s_available {
      (
        "No nodes",
        "The cluster reported no nodes. Add one to start scheduling workloads.",
      )
    } else {
      (
        "Kubernetes unavailable",
        "Nodes show up here once the cluster API is reachable.",
      )
    };
    empty_state(Icon::new(AppIcon::Machine), title, description, Vec::new(), cx)
  }

  fn render_no_results(&self, cx: &mut Context<'_, Self>) -> gpui::Div {
    empty_state(
      Icon::new(AppIcon::Search),
      "No matches",
      format!("No nodes match \"{}\".", self.search_query),
      Vec::new(),
      cx,
    )
  }
}

impl gpui::EventEmitter<NodeListEvent> for NodeList {}

impl Render for NodeList {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let state = self.docker_state.read(cx);
    let total = state.nodes.len();
    let nodes_state = state.nodes_state.clone();

    let filtered = self.list_state.read(cx).delegate().filtered_nodes(cx).len();
    let is_filtering = !self.search_query.is_empty();

    let subtitle = match &nodes_state {
      LoadState::NotLoaded | LoadState::Loading => "Loading...".to_string(),
      LoadState::Error(_) => "Error loading".to_string(),
      LoadState::Loaded => {
        if is_filtering {
          format!("{filtered} of {total}")
        } else {
          format!("{total} total")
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
              .child("Nodes"),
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
            toolbar_button("search", Icon::new(AppIcon::Search), "Search", search_visible).on_click(cx.listener(
              |this, _ev, window, cx| {
                this.toggle_search(window, cx);
              },
            )),
          )
          .child(
            toolbar_button("nodes-refresh", Icon::new(AppIcon::Refresh), "Refresh", false)
              .on_click(|_, _, cx| services::refresh_nodes(cx)),
          )
          .child(
            Button::new("nodes-add")
              .label("Add")
              .icon(Icon::new(AppIcon::Plus))
              .primary()
              .small()
              .on_click(|_, window, cx| super::join_dialog::open_add_node_dialog(window, cx)),
          ),
      );

    let search_bar = search_visible.then(|| {
      let clear = (!self.search_query.is_empty()).then(|| {
        Button::new("clear-search")
          .icon(IconName::Close)
          .ghost()
          .xsmall()
          .on_click(cx.listener(|this, _ev, window, cx| {
            this.toggle_search(window, cx);
          }))
      });
      let input = self
        .search_input
        .clone()
        .map(|input| Input::new(&input).small().appearance(false).w_full());
      search_bar(div().children(input), clear, cx)
    });

    let content: gpui::Div = match &nodes_state {
      LoadState::NotLoaded | LoadState::Loading => render_loading("nodes", cx),
      LoadState::Error(e) => {
        let msg = e.clone();
        render_k8s_error("nodes", &msg, |_ev, _window, cx| services::refresh_nodes(cx), cx)
      }
      LoadState::Loaded => {
        if filtered == 0 && is_filtering {
          self.render_no_results(cx)
        } else if filtered == 0 {
          self.render_empty(cx)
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
          .id("node-list-scroll")
          .flex_1()
          .min_h_0()
          .overflow_hidden()
          .child(content),
      )
  }
}
