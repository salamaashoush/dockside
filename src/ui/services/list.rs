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
use crate::kubernetes::ServiceInfo;
use crate::services;
use crate::state::{DockerState, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{
  PAGE_INSET, ResourceRow, Tone, empty_state, icon_tile, meta_chip, meta_line, render_k8s_error, render_loading,
  search_bar, toolbar_button,
};

const MAX_PORT_CHIPS: usize = 3;

/// Service list events emitted to parent
pub enum ServiceListEvent {
  Selected(Box<ServiceInfo>),
}

/// Delegate for the service list
pub struct ServiceListDelegate {
  docker_state: Entity<DockerState>,
  search_query: String,
}

impl ServiceListDelegate {
  fn services(&self, cx: &App) -> Vec<ServiceInfo> {
    let state = self.docker_state.read(cx);
    if state.selected_namespace == "all" {
      state.services.clone()
    } else {
      state
        .services
        .iter()
        .filter(|s| s.namespace == state.selected_namespace)
        .cloned()
        .collect()
    }
  }

  fn filtered_services(&self, cx: &App) -> Vec<ServiceInfo> {
    let services = self.services(cx);
    if self.search_query.is_empty() {
      return services;
    }

    let query = self.search_query.to_lowercase();
    services
      .iter()
      .filter(|s| {
        s.name.to_lowercase().contains(&query)
          || s.namespace.to_lowercase().contains(&query)
          || s.service_type.to_lowercase().contains(&query)
      })
      .cloned()
      .collect()
  }

  pub fn set_search_query(&mut self, query: String) {
    self.search_query = query;
  }
}

impl ListDelegate for ServiceListDelegate {
  type Item = ListItem;

  fn items_count(&self, _section: usize, cx: &App) -> usize {
    self.filtered_services(cx).len()
  }

  fn render_item(
    &mut self,
    ix: IndexPath,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<Self::Item> {
    let services = self.filtered_services(cx);
    let service = services.get(ix.row)?;

    // Use global selection as single source of truth
    let global_selection = &self.docker_state.read(cx).selection;
    let is_selected = matches!(global_selection, Selection::Service { name, namespace } if *name == service.name && *namespace == service.namespace);
    let service_name = service.name.clone();
    let service_namespace = service.namespace.clone();
    let pin_favorite = crate::state::FavoriteRef::Service {
      name: service.name.clone(),
      namespace: service.namespace.clone(),
    };
    let pinned = services::is_favorite(&pin_favorite, cx);

    // Check if this is a system service (don't allow delete)
    let is_system_service = matches!(
      service.namespace.as_str(),
      "kube-system" | "kube-public" | "kube-node-lease"
    ) || (service.namespace == "default" && service.name == "kubernetes");

    let row = SharedString::from(format!("svc-{}-{}", service.namespace, service.name));

    let menu_button = Button::new(SharedString::from(format!("{row}-menu")))
      .icon(IconName::Ellipsis)
      .ghost()
      .xsmall()
      .dropdown_menu(move |menu, _window, _cx| {
        let name = service_name.clone();
        let ns = service_namespace.clone();

        let mut menu = menu
          .item(PopupMenuItem::new("View YAML").icon(IconName::File).on_click({
            let name = name.clone();
            let ns = ns.clone();
            move |_, _, cx| {
              services::open_service_yaml(name.clone(), ns.clone(), cx);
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

        // Only show delete for non-system services
        if !is_system_service {
          menu = menu
            .separator()
            .item(PopupMenuItem::new("Delete").icon(Icon::new(AppIcon::Trash)).on_click({
              let name = name.clone();
              let ns = ns.clone();
              move |_, _, cx| {
                services::delete_service(name.clone(), ns.clone(), cx);
              }
            }));
        }

        menu
      });

    let cluster_ip = match service.cluster_ip.as_deref() {
      Some("None") => "headless".to_string(),
      Some(ip) => ip.to_string(),
      None => String::new(),
    };

    let mut row_el = ResourceRow::new(service.name.clone())
      .leading(icon_tile(Icon::new(AppIcon::Service), Tone::Accent, cx))
      .meta(meta_line(
        [
          service.namespace.clone(),
          cluster_ip,
          service.external_ips.join(", "),
          service.age.clone(),
        ],
        cx,
      ))
      .title_suffix(meta_chip(service.service_type.clone(), cx));
    for port in service.ports.iter().take(MAX_PORT_CHIPS) {
      let label = match port.node_port {
        Some(node_port) => format!("{}:{}/{}", port.port, node_port, port.protocol),
        None => format!("{}/{}", port.port, port.protocol),
      };
      row_el = row_el.title_suffix(meta_chip(label, cx));
    }
    if service.ports.len() > MAX_PORT_CHIPS {
      row_el = row_el.title_suffix(meta_chip(format!("+{}", service.ports.len() - MAX_PORT_CHIPS), cx));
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

/// Self-contained service list component
pub struct ServiceList {
  docker_state: Entity<DockerState>,
  list_state: Entity<ListState<ServiceListDelegate>>,
  search_input: Option<Entity<InputState>>,
  search_visible: bool,
  search_query: String,
}

impl ServiceList {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    let delegate = ServiceListDelegate {
      docker_state: docker_state.clone(),
      search_query: String::new(),
    };

    let list_state = cx.new(|cx| ListState::new(delegate, window, cx));

    // Subscribe to list events
    cx.subscribe(&list_state, |_this, state, event: &ListEvent, cx| match event {
      ListEvent::Select(ix) | ListEvent::Confirm(ix) => {
        let delegate = state.read(cx).delegate();
        let filtered = delegate.filtered_services(cx);
        if let Some(service) = filtered.get(ix.row) {
          cx.emit(ServiceListEvent::Selected(Box::new(service.clone())));
        }
      }
      ListEvent::Cancel => {}
    })
    .detach();

    // Subscribe to docker state changes to refresh list
    cx.subscribe(&docker_state, |this, _state, event: &StateChanged, cx| {
      if matches!(
        event,
        StateChanged::ServicesUpdated
          | StateChanged::NamespacesUpdated
          | StateChanged::MachinesUpdated
          | StateChanged::SelectionChanged
      ) {
        this.list_state.update(cx, |_state, cx| {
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
      let input_state = cx.new(|cx| InputState::new(window, cx).placeholder("Search services..."));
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
    let state = self.docker_state.read(cx);

    if state.k8s_available {
      return empty_state(
        Icon::new(AppIcon::Service),
        "No services",
        "Services in the selected namespace show up here. Create one here or expose a workload with kubectl.",
        vec![
          Button::new("empty-create")
            .label("Create service")
            .icon(Icon::new(AppIcon::Plus))
            .primary()
            .small()
            .on_click(|_, window, cx| crate::ui::dialogs::open_create_service_dialog(window, cx))
            .into_any_element(),
          Button::new("copy-example")
            .label("Copy kubectl expose")
            .icon(IconName::Copy)
            .ghost()
            .small()
            .on_click(|_ev, _window, cx| {
              cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                "kubectl expose pod nginx --type=NodePort --port=80".to_string(),
              ));
            })
            .into_any_element(),
        ],
        cx,
      );
    }

    // Check if there's a running VM without K8s that we can enable K8s on
    let running_vm_without_k8s = state
      .colima_vms()
      .find(|vm| vm.status.is_running() && !vm.kubernetes)
      .map(|vm| vm.name.clone());

    // Check if there's a running VM WITH K8s enabled (but API not responding)
    let running_vm_with_k8s = state
      .colima_vms()
      .find(|vm| vm.status.is_running() && vm.kubernetes)
      .map(|vm| vm.name.clone());

    let (message, action) = if let Some(vm_name) = running_vm_without_k8s {
      (
        "Kubernetes is not enabled on the current machine.",
        Some(
          Button::new("enable-k8s")
            .label(format!("Enable Kubernetes on '{vm_name}'"))
            .primary()
            .small()
            .on_click(move |_ev, _window, cx| {
              services::enable_kubernetes(vm_name.clone(), cx);
            }),
        ),
      )
    } else if let Some(vm_name) = running_vm_with_k8s {
      (
        "The Kubernetes API is not responding.",
        Some(
          Button::new("restart-k8s")
            .label(format!("Restart '{vm_name}'"))
            .primary()
            .small()
            .on_click(move |_ev, _window, cx| {
              services::restart_machine(vm_name.clone(), cx);
            }),
        ),
      )
    } else {
      ("Start a Colima VM with Kubernetes enabled.", None)
    };

    empty_state(
      Icon::new(AppIcon::Service),
      "Kubernetes unavailable",
      message,
      action.into_iter().map(IntoElement::into_any_element).collect(),
      cx,
    )
  }

  fn render_no_results(&self, cx: &mut Context<'_, Self>) -> gpui::Div {
    empty_state(
      Icon::new(AppIcon::Search),
      "No matches",
      format!("No services match \"{}\".", self.search_query),
      Vec::new(),
      cx,
    )
  }
}

impl gpui::EventEmitter<ServiceListEvent> for ServiceList {}

impl Render for ServiceList {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let state = self.docker_state.read(cx);
    let total_count = state.services.len();
    let services_state = state.services_state.clone();

    let filtered_count = self.list_state.read(cx).delegate().filtered_services(cx).len();
    let is_filtering = !self.search_query.is_empty();
    let services_empty = filtered_count == 0;

    let subtitle = match &services_state {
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
              .child("Services"),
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
            toolbar_button("services-refresh", Icon::new(AppIcon::Refresh), "Refresh", false)
              .on_click(|_, _, cx| services::refresh_services(cx)),
          )
          .child(
            Button::new("service-create")
              .label("Create")
              .icon(Icon::new(AppIcon::Plus))
              .primary()
              .small()
              .on_click(|_, window, cx| crate::ui::dialogs::open_create_service_dialog(window, cx)),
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

    let content: gpui::Div = match &services_state {
      LoadState::NotLoaded | LoadState::Loading => render_loading("services", cx),
      LoadState::Error(e) => {
        let error_msg = e.clone();
        render_k8s_error(
          "services",
          &error_msg,
          |_ev, _window, cx| {
            services::refresh_services(cx);
          },
          cx,
        )
      }
      LoadState::Loaded => {
        if services_empty && !is_filtering {
          self.render_empty(cx)
        } else if services_empty && is_filtering {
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
          .id("service-list-scroll")
          .flex_1()
          .min_h_0()
          .overflow_hidden()
          .child(content),
      )
  }
}
