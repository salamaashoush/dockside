use gpui_kit::component::{
  Icon, IconName, IndexPath, Sizable,
  button::{Button, ButtonVariants},
  input::{Input, InputState},
  list::{List, ListDelegate, ListEvent, ListItem, ListState},
  menu::{DropdownMenu, PopupMenuItem},
};
use gpui_kit::{App, Context, Entity, Render, SharedString, Styled, Window, div, prelude::*, px};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{DockerState, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{
  PageHeader, ResourceRow, Tone, empty_state, icon_tile, meta_chip, meta_line, render_error, render_loading,
  search_bar, section_label, toolbar_button,
};
use crate::ui::destructive::Destructive;
use dockside_core::docker::NetworkInfo;

/// Network list events emitted to parent
pub enum NetworkListEvent {
  Selected(Box<NetworkInfo>),
}

/// Delegate for the network list
pub struct NetworkListDelegate {
  docker_state: Entity<DockerState>,
  search_query: String,
  /// Cached list: (`section_index`, `is_system`, networks)
  sections: Vec<(bool, Vec<NetworkInfo>)>,
}

impl NetworkListDelegate {
  fn rebuild_sections(&mut self, cx: &App) {
    let state = self.docker_state.read(cx);

    let mut system = Vec::new();
    let mut custom = Vec::new();

    // Filter networks based on search query
    let query = self.search_query.to_lowercase();
    let networks: Vec<&NetworkInfo> = if query.is_empty() {
      state.networks.iter().collect()
    } else {
      state
        .networks
        .iter()
        .filter(|n| {
          n.name.to_lowercase().contains(&query)
            || n.driver.to_lowercase().contains(&query)
            || n.id.to_lowercase().contains(&query)
        })
        .collect()
    };

    for network in networks {
      if network.is_system_network() {
        system.push(network.clone());
      } else {
        custom.push(network.clone());
      }
    }

    self.sections.clear();
    if !custom.is_empty() {
      self.sections.push((false, custom));
    }
    if !system.is_empty() {
      self.sections.push((true, system));
    }
  }

  fn get_network(&self, ix: IndexPath) -> Option<&NetworkInfo> {
    self
      .sections
      .get(ix.section)
      .and_then(|(_, networks)| networks.get(ix.row))
  }

  pub fn set_search_query(&mut self, query: String, cx: &App) {
    self.search_query = query;
    self.rebuild_sections(cx);
  }

  pub fn total_filtered_count(&self) -> usize {
    self.sections.iter().map(|(_, nets)| nets.len()).sum()
  }
}

impl ListDelegate for NetworkListDelegate {
  type Item = ListItem;

  fn sections_count(&self, _cx: &App) -> usize {
    self.sections.len()
  }

  fn items_count(&self, section: usize, _cx: &App) -> usize {
    self.sections.get(section).map_or(0, |(_, nets)| nets.len())
  }

  fn render_section_header(
    &mut self,
    section: usize,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<impl IntoElement> {
    let (is_system, networks) = self.sections.get(section)?;
    let title = if *is_system { "System" } else { "Custom" };
    Some(section_label(title, Some(networks.len()), cx))
  }

  fn render_item(
    &mut self,
    ix: IndexPath,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<Self::Item> {
    let network = self.get_network(ix)?.clone();

    // Use global selection as single source of truth
    let global_selection = &self.docker_state.read(cx).selection;
    let is_selected = matches!(global_selection, Selection::Network(id) if *id == network.id);
    let network_id = network.id.clone();
    let is_system = network.is_system_network();

    let containers_text = match network.container_count() {
      0 => "No containers".to_string(),
      1 => "1 container".to_string(),
      n => format!("{n} containers"),
    };
    let subnet = network
      .ipam
      .as_ref()
      .and_then(|ipam| ipam.config.iter().find_map(|c| c.subnet.clone()))
      .unwrap_or_default();

    let row = SharedString::from(format!("net-{network_id}"));
    let id = network_id.clone();

    let menu_button = (!is_system).then(|| {
      Button::new(SharedString::from(format!("{row}-menu")))
        .icon(IconName::Ellipsis)
        .ghost()
        .xsmall()
        .dropdown_menu({
          let id = id.clone();
          let name = network.name.clone();
          move |menu, _window, _cx| {
            let id_for_delete = id.clone();
            let name_for_delete = name.clone();
            menu.item(
              PopupMenuItem::new("Delete…")
                .icon(Icon::new(AppIcon::Trash))
                .on_click(move |_, window, cx| {
                  Destructive::DeleteNetwork {
                    id: id_for_delete.clone(),
                    name: name_for_delete.clone(),
                  }
                  .request(window, cx);
                }),
            )
          }
        })
    });

    let tone = if is_system { Tone::Neutral } else { Tone::Accent };
    let row_el = ResourceRow::new(network.name.clone())
      .leading(icon_tile(Icon::new(AppIcon::Network), tone, cx))
      .title_suffix(meta_chip(network.driver.clone(), cx))
      .when(is_system, |el| el.title_suffix(meta_chip("System", cx)))
      .meta(meta_line([network.scope.clone(), containers_text, subnet], cx))
      .when_some(menu_button, ResourceRow::trailing);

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
    // Selection is managed globally via DockerState.selection
    cx.notify();
  }
}

/// Self-contained network list component
pub struct NetworkList {
  docker_state: Entity<DockerState>,
  list_state: Entity<ListState<NetworkListDelegate>>,
  search_input: Option<Entity<InputState>>,
  search_visible: bool,
  search_query: String,
}

impl NetworkList {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    let mut delegate = NetworkListDelegate {
      docker_state: docker_state.clone(),
      search_query: String::new(),
      sections: Vec::new(),
    };

    // Build initial sections
    delegate.rebuild_sections(cx);

    let list_state = cx.new(|cx| ListState::new(delegate, window, cx));

    // Subscribe to list events
    cx.subscribe(&list_state, |_this, state, event: &ListEvent, cx| match event {
      ListEvent::Select(ix) | ListEvent::Confirm(ix) => {
        let delegate = state.read(cx).delegate();
        if let Some(network) = delegate.get_network(*ix) {
          cx.emit(NetworkListEvent::Selected(Box::new(network.clone())));
        }
      }
      ListEvent::Cancel => {}
    })
    .detach();

    // Subscribe to docker state changes to refresh list
    cx.subscribe(&docker_state, |this, _state, event: &StateChanged, cx| {
      if matches!(event, StateChanged::NetworksUpdated | StateChanged::SelectionChanged) {
        this.list_state.update(cx, |state, cx| {
          state.delegate_mut().rebuild_sections(cx);
          cx.notify();
        });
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
      let input_state = cx.new(|cx| InputState::new(window, cx).placeholder("Search networks..."));
      self.search_input = Some(input_state);
    }
  }

  fn sync_search_query(&mut self, cx: &mut Context<'_, Self>) {
    if let Some(input) = &self.search_input {
      let current_text = input.read(cx).text().to_string();
      if current_text != self.search_query {
        current_text.clone_into(&mut self.search_query);
        self.list_state.update(cx, |state, cx| {
          state.delegate_mut().set_search_query(current_text, cx);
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
        state.delegate_mut().set_search_query(String::new(), cx);
        cx.notify();
      });
    }
    cx.notify();
  }

  fn render_empty(cx: &mut Context<'_, Self>) -> gpui_kit::Div {
    empty_state(
      Icon::new(AppIcon::Network),
      "No networks",
      "Custom networks let containers reach each other by name. Create one, or start a compose project.",
      vec![
        Button::new("empty-create")
          .label("Create network")
          .icon(Icon::new(AppIcon::Plus))
          .primary()
          .small()
          .on_click(|_, window, cx| crate::ui::dialogs::open_create_network_dialog(window, cx))
          .into_any_element(),
        Button::new("empty-copy")
          .label("Copy docker network create mynetwork")
          .icon(IconName::Copy)
          .ghost()
          .small()
          .on_click(|_, _, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
              "docker network create mynetwork".to_string(),
            ));
          })
          .into_any_element(),
      ],
      cx,
    )
  }

  fn count_networks(&self, cx: &App) -> usize {
    self.docker_state.read(cx).networks.len()
  }

  fn render_no_results(&self, cx: &mut Context<'_, Self>) -> gpui_kit::Div {
    empty_state(
      Icon::new(AppIcon::Search),
      "No matches",
      format!("No networks match \"{}\".", self.search_query),
      Vec::new(),
      cx,
    )
  }
}

impl gpui_kit::EventEmitter<NetworkListEvent> for NetworkList {}

impl Render for NetworkList {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let state = self.docker_state.read(cx);
    let networks_state = state.networks_state.clone();
    let total_count = self.count_networks(cx);

    // Get filtered count
    let filtered_count = self.list_state.read(cx).delegate().total_filtered_count();
    let is_filtering = !self.search_query.is_empty();
    let networks_empty = filtered_count == 0;

    let search_visible = self.search_visible;

    // Ensure search input exists if visible and sync query
    if search_visible {
      self.ensure_search_input(window, cx);
      self.sync_search_query(cx);
    }

    let subtitle = match &networks_state {
      LoadState::NotLoaded | LoadState::Loading => "Loading...".to_string(),
      LoadState::Error(_) => "Error loading".to_string(),
      LoadState::Loaded => {
        if is_filtering {
          format!("{filtered_count} of {total_count} networks")
        } else {
          format!("{total_count} networks")
        }
      }
    };

    let toolbar = PageHeader::new("Networks")
      .subtitle(subtitle)
      .action(
        toolbar_button("search", Icon::new(AppIcon::Search), "Search", search_visible).on_click(cx.listener(
          |this, _ev, window, cx| {
            this.toggle_search(window, cx);
          },
        )),
      )
      .action(
        Button::new("network-create")
          .label("Create")
          .icon(Icon::new(AppIcon::Plus))
          .primary()
          .small()
          .on_click(|_, window, cx| crate::ui::dialogs::open_create_network_dialog(window, cx)),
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

    let content: gpui_kit::Div = match &networks_state {
      LoadState::NotLoaded | LoadState::Loading => render_loading("networks", cx),
      LoadState::Error(e) => {
        let error_msg = e.clone();
        render_error(
          "networks",
          &error_msg,
          |_ev, _window, cx| {
            services::refresh_networks(cx);
          },
          cx,
        )
      }
      LoadState::Loaded => {
        if networks_empty && !is_filtering {
          Self::render_empty(cx)
        } else if networks_empty && is_filtering {
          self.render_no_results(cx)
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
          .id("network-list-scroll")
          .flex_1()
          .min_h_0()
          .overflow_hidden()
          .child(content),
      )
  }
}
