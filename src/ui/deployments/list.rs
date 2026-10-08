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
use crate::kubernetes::DeploymentInfo;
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

/// Deployment list events emitted to parent
pub enum DeploymentListEvent {
  Selected(DeploymentInfo),
}

/// Delegate for the deployment list
pub struct DeploymentListDelegate {
  docker_state: Entity<DockerState>,
  search_query: String,
}

impl DeploymentListDelegate {
  fn deployments(&self, cx: &App) -> Vec<DeploymentInfo> {
    let state = self.docker_state.read(cx);
    if state.selected_namespace == "all" {
      state.deployments.clone()
    } else {
      state
        .deployments
        .iter()
        .filter(|d| d.namespace == state.selected_namespace)
        .cloned()
        .collect()
    }
  }

  fn filtered_deployments(&self, cx: &App) -> Vec<DeploymentInfo> {
    let deployments = self.deployments(cx);
    if self.search_query.is_empty() {
      return deployments;
    }

    let query = self.search_query.to_lowercase();
    deployments
      .iter()
      .filter(|d| d.name.to_lowercase().contains(&query) || d.namespace.to_lowercase().contains(&query))
      .cloned()
      .collect()
  }

  pub fn set_search_query(&mut self, query: String) {
    self.search_query = query;
  }
}

impl ListDelegate for DeploymentListDelegate {
  type Item = ListItem;

  fn items_count(&self, _section: usize, cx: &App) -> usize {
    self.filtered_deployments(cx).len()
  }

  fn render_item(
    &mut self,
    ix: IndexPath,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<Self::Item> {
    let deployments = self.filtered_deployments(cx);
    let deployment = deployments.get(ix.row)?;

    // Use global selection as single source of truth
    let global_selection = &self.docker_state.read(cx).selection;
    let is_selected = matches!(global_selection, Selection::Deployment { name, namespace } if *name == deployment.name && *namespace == deployment.namespace);
    let deployment_name = deployment.name.clone();
    let deployment_namespace = deployment.namespace.clone();
    let pin_favorite = crate::state::FavoriteRef::Deployment {
      name: deployment.name.clone(),
      namespace: deployment.namespace.clone(),
    };
    let pinned = services::is_favorite(&pin_favorite, cx);

    // Check if this is a system deployment (don't allow delete)
    let is_system_deployment = matches!(
      deployment.namespace.as_str(),
      "kube-system" | "kube-public" | "kube-node-lease"
    );

    let tone = replica_tone(deployment.ready_replicas, deployment.replicas);
    let current_replicas = deployment.replicas;
    let row = SharedString::from(format!("deploy-{}-{}", deployment.namespace, deployment.name));

    let menu_button = Button::new(SharedString::from(format!("{row}-menu")))
      .icon(IconName::Ellipsis)
      .ghost()
      .xsmall()
      .dropdown_menu(move |menu, _window, _cx| {
        let name = deployment_name.clone();
        let ns = deployment_namespace.clone();

        let mut menu = menu
          .item(PopupMenuItem::new("Scale").icon(IconName::Settings2).on_click({
            let name = name.clone();
            let ns = ns.clone();
            move |_, _, cx| {
              services::request_scale_dialog(name.clone(), ns.clone(), current_replicas, cx);
            }
          }))
          .item(
            PopupMenuItem::new("Restart")
              .icon(Icon::new(AppIcon::Restart))
              .on_click({
                let name = name.clone();
                let ns = ns.clone();
                move |_, _, cx| {
                  services::restart_deployment(name.clone(), ns.clone(), cx);
                }
              }),
          )
          .separator()
          .item(PopupMenuItem::new("View YAML").icon(IconName::File).on_click({
            let name = name.clone();
            let ns = ns.clone();
            move |_, _, cx| {
              services::open_deployment_yaml(name.clone(), ns.clone(), cx);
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

        // Only show delete for non-system deployments
        if !is_system_deployment {
          menu = menu
            .separator()
            .item(PopupMenuItem::new("Delete").icon(Icon::new(AppIcon::Trash)).on_click({
              let name = name.clone();
              let ns = ns.clone();
              move |_, _, cx| {
                services::delete_deployment(name.clone(), ns.clone(), cx);
              }
            }));
        }

        menu
      });

    let restart_action = {
      let name = deployment.name.clone();
      let ns = deployment.namespace.clone();
      row_action(
        SharedString::from(format!("{row}-restart")),
        Icon::new(AppIcon::Restart),
        "Restart",
      )
      .on_click(move |_, _, cx| {
        cx.stop_propagation();
        services::restart_deployment(name.clone(), ns.clone(), cx);
      })
    };

    let row_el = ResourceRow::new(deployment.name.clone())
      .leading(icon_tile(Icon::new(AppIcon::Deployment), tone, cx))
      .meta(meta_line(
        [
          deployment.namespace.clone(),
          deployment.images.join(", "),
          deployment.age.clone(),
        ],
        cx,
      ))
      .trailing(status_badge(deployment.ready_display(), tone, cx))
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
    // Selection is managed globally via DockerState.selection
    cx.notify();
  }
}

/// Self-contained deployment list component
pub struct DeploymentList {
  docker_state: Entity<DockerState>,
  list_state: Entity<ListState<DeploymentListDelegate>>,
  search_input: Option<Entity<InputState>>,
  search_visible: bool,
  search_query: String,
}

impl DeploymentList {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    let delegate = DeploymentListDelegate {
      docker_state: docker_state.clone(),
      search_query: String::new(),
    };

    let list_state = cx.new(|cx| ListState::new(delegate, window, cx));

    // Subscribe to list events
    cx.subscribe(&list_state, |_this, state, event: &ListEvent, cx| match event {
      ListEvent::Select(ix) | ListEvent::Confirm(ix) => {
        let delegate = state.read(cx).delegate();
        let filtered = delegate.filtered_deployments(cx);
        if let Some(deployment) = filtered.get(ix.row) {
          cx.emit(DeploymentListEvent::Selected(deployment.clone()));
        }
      }
      ListEvent::Cancel => {}
    })
    .detach();

    // Subscribe to docker state changes to refresh list
    cx.subscribe(&docker_state, |this, _state, event: &StateChanged, cx| {
      if matches!(
        event,
        StateChanged::DeploymentsUpdated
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
      let input_state = cx.new(|cx| InputState::new(window, cx).placeholder("Search deployments..."));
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
        Icon::new(AppIcon::Deployment),
        "No deployments",
        "Deployments in the selected namespace show up here. Create one here or with kubectl.",
        vec![
          Button::new("empty-create")
            .label("Create deployment")
            .icon(Icon::new(AppIcon::Plus))
            .primary()
            .small()
            .on_click(|_, window, cx| crate::ui::dialogs::open_create_deployment_dialog(window, cx))
            .into_any_element(),
          Button::new("copy-example")
            .label("Copy kubectl create deployment")
            .icon(IconName::Copy)
            .ghost()
            .small()
            .on_click(|_ev, _window, cx| {
              cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                "kubectl create deployment nginx --image=nginx".to_string(),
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
      Icon::new(AppIcon::Deployment),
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
      format!("No deployments match \"{}\".", self.search_query),
      Vec::new(),
      cx,
    )
  }
}

impl gpui::EventEmitter<DeploymentListEvent> for DeploymentList {}

impl Render for DeploymentList {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let state = self.docker_state.read(cx);
    let total_count = state.deployments.len();
    let deployments_state = state.deployments_state.clone();

    let filtered_count = self.list_state.read(cx).delegate().filtered_deployments(cx).len();
    let is_filtering = !self.search_query.is_empty();
    let deployments_empty = filtered_count == 0;

    let subtitle = match &deployments_state {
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
              .child("Deployments"),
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
            toolbar_button("deployments-refresh", Icon::new(AppIcon::Refresh), "Refresh", false)
              .on_click(|_, _, cx| services::refresh_deployments(cx)),
          )
          .child(
            Button::new("deployment-create")
              .label("Create")
              .icon(Icon::new(AppIcon::Plus))
              .primary()
              .small()
              .on_click(|_, window, cx| crate::ui::dialogs::open_create_deployment_dialog(window, cx)),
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

    let content: gpui::Div = match &deployments_state {
      LoadState::NotLoaded | LoadState::Loading => render_loading("deployments", cx),
      LoadState::Error(e) => {
        let error_msg = e.clone();
        render_k8s_error(
          "deployments",
          &error_msg,
          |_ev, _window, cx| {
            services::refresh_deployments(cx);
          },
          cx,
        )
      }
      LoadState::Loaded => {
        if deployments_empty && !is_filtering {
          self.render_empty(cx)
        } else if deployments_empty && is_filtering {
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
          .id("deployment-list-scroll")
          .flex_1()
          .min_h_0()
          .overflow_hidden()
          .child(content),
      )
  }
}
