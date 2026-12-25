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
use crate::state::{DockerState, LoadState, Selection, StateChanged, docker_state, settings_state};
use crate::ui::components::{
  PageHeader, ResourceRow, Tone, empty_state, icon_tile, meta_chip, meta_line, render_error, render_loading,
  row_action, search_bar, status_badge, toolbar_button,
};
use crate::ui::destructive::Destructive;
use dockside_core::colima::{Machine, MachineId};

/// Machine list events emitted to parent
pub enum MachineListEvent {
  Selected(Box<Machine>),
}

/// Delegate for the machine list
pub struct MachineListDelegate {
  docker_state: Entity<DockerState>,
  search_query: String,
}

impl MachineListDelegate {
  fn machines<'a>(&self, cx: &'a App) -> &'a Vec<Machine> {
    &self.docker_state.read(cx).machines
  }

  fn filtered_machines(&self, cx: &App) -> Vec<Machine> {
    let machines = self.machines(cx);
    if self.search_query.is_empty() {
      return machines.clone();
    }

    let query = self.search_query.to_lowercase();
    machines
      .iter()
      .filter(|m| {
        m.name().to_lowercase().contains(&query)
          || m.arch().to_lowercase().contains(&query)
          || m.status_display().to_lowercase().contains(&query)
      })
      .cloned()
      .collect()
  }

  pub fn set_search_query(&mut self, query: String) {
    self.search_query = query;
  }
}

impl ListDelegate for MachineListDelegate {
  type Item = ListItem;

  fn items_count(&self, _section: usize, cx: &App) -> usize {
    self.filtered_machines(cx).len()
  }

  fn render_item(
    &mut self,
    ix: IndexPath,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<Self::Item> {
    let machines = self.filtered_machines(cx);
    let machine = machines.get(ix.row)?;

    // Use global selection as single source of truth
    let global_selection = &self.docker_state.read(cx).selection;
    let machine_id = machine.id();
    let is_selected = matches!(global_selection, Selection::Machine(id) if *id == machine_id);
    let is_running = machine.is_running();
    let machine_name = machine.name().to_string();

    let tone = if is_running { Tone::Success } else { Tone::Neutral };
    let vm = machine.as_colima();
    let runtime = vm.map_or_else(|| machine.machine_type().to_string(), |vm| vm.runtime.to_string());
    let cpus = match machine.cpus() {
      0 => String::new(),
      1 => "1 CPU".to_string(),
      n => format!("{n} CPUs"),
    };
    let memory = if machine.memory() > 0 {
      format!("{:.0} GB memory", machine.memory_gb())
    } else {
      String::new()
    };
    let disk = vm
      .filter(|vm| vm.disk > 0)
      .map_or_else(String::new, |vm| format!("{:.0} GB disk", vm.disk_gb()));

    // Different icon for Host vs Colima
    let icon = if machine.is_host() {
      AppIcon::Container // Use Container icon for Host Docker
    } else {
      AppIcon::Machine
    };

    // Three-dot menu button - different for Host vs Colima
    let name = machine_name.clone();
    let running = is_running;
    let is_host_machine = machine.is_host();
    let has_k8s = machine.as_colima().is_some_and(|vm| vm.kubernetes);
    let row = SharedString::from(if is_host_machine {
      "machine-host".to_string()
    } else {
      format!("machine-colima-{machine_name}")
    });

    let menu_button = {
      let n = name.clone();
      Button::new(SharedString::from(format!("{row}-menu")))
        .icon(IconName::Ellipsis)
        .ghost()
        .xsmall()
        .dropdown_menu(move |menu, _window, _cx| {
          let mut menu = menu;
          let n = n.clone();

          if is_host_machine {
            // Host machine menu - limited actions
            menu = menu
              .item(
                PopupMenuItem::new("Set as Active")
                  .icon(IconName::CircleCheck)
                  .on_click(move |_, _, cx| {
                    services::switch_runtime(&MachineId::Host, cx);
                  }),
              )
              .item(
                PopupMenuItem::new("Configure")
                  .icon(Icon::new(AppIcon::Edit))
                  .on_click(move |_, _, cx| {
                    docker_state(cx).update(cx, |_, cx| {
                      cx.emit(StateChanged::ConfigureHostRequest);
                    });
                  }),
              )
              .separator()
              .item(
                PopupMenuItem::new("Restart Docker")
                  .icon(Icon::new(AppIcon::Restart))
                  .on_click(move |_, _, cx| {
                    services::restart_docker_daemon(cx);
                  }),
              )
              .item(
                PopupMenuItem::new("System Prune")
                  .icon(Icon::new(AppIcon::Trash))
                  .on_click(move |_, _, cx| {
                    services::docker_system_prune(false, cx);
                  }),
              );
          } else if running {
            // Colima VM running menu
            menu = menu
              .item(
                PopupMenuItem::new("Set as Default")
                  .icon(IconName::CircleCheck)
                  .on_click({
                    let n = n.clone();
                    move |_, _, cx| {
                      services::set_default_machine(n.clone(), has_k8s, cx);
                    }
                  }),
              )
              .separator()
              .item(PopupMenuItem::new("Stop").icon(Icon::new(AppIcon::Stop)).on_click({
                let n = n.clone();
                move |_, _, cx| {
                  services::stop_machine(n.clone(), cx);
                }
              }))
              .item(
                PopupMenuItem::new("Restart")
                  .icon(Icon::new(AppIcon::Restart))
                  .on_click({
                    let n = n.clone();
                    move |_, _, cx| {
                      services::restart_machine(n.clone(), cx);
                    }
                  }),
              )
              .item(
                PopupMenuItem::new("Update Runtime")
                  .icon(Icon::new(AppIcon::Refresh))
                  .on_click({
                    let n = n.clone();
                    move |_, _, cx| {
                      services::update_machine_runtime(n.clone(), cx);
                    }
                  }),
              )
              .separator()
              .item(
                PopupMenuItem::new("Terminal")
                  .icon(Icon::new(AppIcon::Terminal))
                  .on_click({
                    let n = n.clone();
                    move |_, _, cx| {
                      services::open_machine_terminal(MachineId::Colima(n.clone()), cx);
                    }
                  }),
              )
              .item(PopupMenuItem::new("Files").icon(Icon::new(AppIcon::Files)).on_click({
                let n = n.clone();
                move |_, _, cx| {
                  services::open_machine_files(MachineId::Colima(n.clone()), cx);
                }
              }));

            // Kubernetes actions
            if has_k8s {
              menu = menu
                .separator()
                .item(
                  PopupMenuItem::new("K8s Start")
                    .icon(Icon::new(AppIcon::Kubernetes))
                    .on_click({
                      let n = n.clone();
                      move |_, _, cx| {
                        services::kubernetes_start(n.clone(), cx);
                      }
                    }),
                )
                .item(
                  PopupMenuItem::new("K8s Stop")
                    .icon(Icon::new(AppIcon::Kubernetes))
                    .on_click({
                      let n = n.clone();
                      move |_, _, cx| {
                        services::kubernetes_stop(n.clone(), cx);
                      }
                    }),
                )
                .item(
                  PopupMenuItem::new("K8s Reset")
                    .icon(Icon::new(AppIcon::Kubernetes))
                    .on_click({
                      let n = n.clone();
                      move |_, _, cx| {
                        services::kubernetes_reset(n.clone(), cx);
                      }
                    }),
                );
            } else {
              // Enable K8s for machines that don't have it
              menu = menu.separator().item(
                PopupMenuItem::new("Enable K8s")
                  .icon(Icon::new(AppIcon::Kubernetes))
                  .on_click({
                    let n = n.clone();
                    move |_, _, cx| {
                      services::enable_kubernetes(n.clone(), cx);
                    }
                  }),
              );
            }

            menu = menu
              .separator()
              .item(PopupMenuItem::new("Edit").icon(Icon::new(AppIcon::Edit)).on_click({
                let n = n.clone();
                move |_, _, cx| {
                  docker_state(cx).update(cx, |_, cx| {
                    cx.emit(StateChanged::EditMachineRequest {
                      machine_id: MachineId::Colima(n.clone()),
                    });
                  });
                }
              }))
              .item(PopupMenuItem::new("Delete…").icon(Icon::new(AppIcon::Trash)).on_click({
                let n = n.clone();
                move |_, window, cx| {
                  Destructive::DeleteMachine { name: n.clone() }.request(window, cx);
                }
              }));
          } else {
            // Colima VM stopped menu
            menu = menu.item(PopupMenuItem::new("Start").icon(Icon::new(AppIcon::Play)).on_click({
              let n = n.clone();
              move |_, _, cx| {
                services::start_machine(n.clone(), cx);
              }
            }));

            menu = menu
              .separator()
              .item(PopupMenuItem::new("Edit").icon(Icon::new(AppIcon::Edit)).on_click({
                let n = n.clone();
                move |_, _, cx| {
                  docker_state(cx).update(cx, |_, cx| {
                    cx.emit(StateChanged::EditMachineRequest {
                      machine_id: MachineId::Colima(n.clone()),
                    });
                  });
                }
              }))
              .item(PopupMenuItem::new("Delete…").icon(Icon::new(AppIcon::Trash)).on_click({
                let n = n.clone();
                move |_, window, cx| {
                  Destructive::DeleteMachine { name: n.clone() }.request(window, cx);
                }
              }));
          }

          menu
        })
    };

    let quick_action = (!is_host_machine).then(|| {
      let n = name.clone();
      if running {
        row_action(
          SharedString::from(format!("{row}-stop")),
          Icon::new(AppIcon::Stop),
          "Stop",
        )
        .on_click(move |_, _, cx| {
          cx.stop_propagation();
          services::stop_machine(n.clone(), cx);
        })
      } else {
        row_action(
          SharedString::from(format!("{row}-start")),
          Icon::new(AppIcon::Play),
          "Start",
        )
        .on_click(move |_, _, cx| {
          cx.stop_propagation();
          services::start_machine(n.clone(), cx);
        })
      }
    });

    let row_el = ResourceRow::new(machine_name.clone())
      .leading(icon_tile(Icon::new(icon), tone, cx))
      .when(is_host_machine, |el| el.title_suffix(meta_chip("Host", cx)))
      .when(has_k8s, |el| el.title_suffix(meta_chip("Kubernetes", cx)))
      .meta(meta_line([runtime, machine.arch().to_string(), cpus, memory, disk], cx))
      .trailing(status_badge(machine.status_display(), tone, cx))
      .when_some(quick_action, ResourceRow::trailing)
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

/// Self-contained machine list component with working context menus
pub struct MachineList {
  docker_state: Entity<DockerState>,
  list_state: Entity<ListState<MachineListDelegate>>,
  search_input: Option<Entity<InputState>>,
  search_visible: bool,
  search_query: String,
}

impl MachineList {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    let delegate = MachineListDelegate {
      docker_state: docker_state.clone(),
      search_query: String::new(),
    };

    let list_state = cx.new(|cx| ListState::new(delegate, window, cx));

    // Subscribe to list events
    cx.subscribe(&list_state, |_this, state, event: &ListEvent, cx| match event {
      ListEvent::Select(ix) | ListEvent::Confirm(ix) => {
        let delegate = state.read(cx).delegate();
        let filtered = delegate.filtered_machines(cx);
        if let Some(machine) = filtered.get(ix.row) {
          cx.emit(MachineListEvent::Selected(Box::new(machine.clone())));
        }
      }
      ListEvent::Cancel => {}
    })
    .detach();

    // Subscribe to docker state changes to refresh list
    cx.subscribe(&docker_state, |this, _state, event: &StateChanged, cx| {
      if matches!(event, StateChanged::MachinesUpdated | StateChanged::SelectionChanged) {
        // Notify list state to re-render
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
      let input_state = cx.new(|cx| InputState::new(window, cx).placeholder("Search machines..."));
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

  fn render_empty(cx: &mut Context<'_, Self>) -> gpui_kit::Div {
    empty_state(
      Icon::new(AppIcon::Machine),
      "No machines",
      "Start Colima to create a Linux VM that runs Docker, containerd or Kubernetes.",
      vec![
        Button::new("new-machine")
          .label("New machine")
          .icon(Icon::new(AppIcon::Plus))
          .primary()
          .small()
          .on_click(|_ev, window, cx| {
            crate::ui::dialogs::open_create_machine_dialog(window, cx);
          })
          .into_any_element(),
      ],
      cx,
    )
  }

  fn render_no_results(&self, cx: &mut Context<'_, Self>) -> gpui_kit::Div {
    empty_state(
      Icon::new(AppIcon::Search),
      "No matches",
      format!("No machines match \"{}\".", self.search_query),
      Vec::new(),
      cx,
    )
  }
}

impl gpui_kit::EventEmitter<MachineListEvent> for MachineList {}

impl Render for MachineList {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let state = self.docker_state.read(cx);
    let total_count = state.machines.len();
    let machines_state = state.machines_state.clone();
    let running_count = state.machines.iter().filter(|m| m.is_running()).count();
    let colima_enabled = settings_state(cx).read(cx).settings.colima_enabled;

    // Get filtered count
    let filtered_count = self.list_state.read(cx).delegate().filtered_machines(cx).len();
    let is_filtering = !self.search_query.is_empty();
    let machines_empty = filtered_count == 0;

    let search_visible = self.search_visible;

    // Ensure search input exists if visible and sync query
    if search_visible {
      self.ensure_search_input(window, cx);
      self.sync_search_query(cx);
    }

    let subtitle = match &machines_state {
      LoadState::NotLoaded | LoadState::Loading => "Loading...".to_string(),
      LoadState::Error(_) => "Error loading".to_string(),
      LoadState::Loaded => {
        if is_filtering {
          format!("{filtered_count} of {total_count} ({running_count} running)")
        } else if running_count > 0 {
          format!("{running_count} running")
        } else {
          "None running".to_string()
        }
      }
    };

    let toolbar = PageHeader::new("Machines")
      .subtitle(subtitle)
      .action(
        toolbar_button("search", Icon::new(AppIcon::Search), "Search", search_visible).on_click(cx.listener(
          |this, _ev, window, cx| {
            this.toggle_search(window, cx);
          },
        )),
      )
      .when(colima_enabled, |header| {
        header
          .action(
            Button::new("machine-create")
              .label("Create")
              .icon(Icon::new(AppIcon::Plus))
              .primary()
              .small()
              .on_click(|_, window, cx| crate::ui::dialogs::open_create_machine_dialog(window, cx)),
          )
          .action(
            toolbar_button(
              "machine-toolbar-actions",
              Icon::new(IconName::Ellipsis),
              "More actions",
              false,
            )
            .dropdown_menu(|menu, _window, _cx| {
              menu
                .item(
                  PopupMenuItem::new("Update All Runtimes")
                    .icon(Icon::new(AppIcon::Refresh))
                    .on_click(|_, _, cx| {
                      services::update_all_machines(cx);
                    }),
                )
                .item(
                  PopupMenuItem::new("Prune Cache")
                    .icon(Icon::new(AppIcon::Trash))
                    .on_click(|_, _, cx| {
                      services::prune_cache(false, cx);
                    }),
                )
                .item(
                  PopupMenuItem::new("Refresh Machines")
                    .icon(Icon::new(AppIcon::Refresh))
                    .on_click(|_, _, cx| {
                      services::refresh_machines(cx);
                    }),
                )
            }),
          )
      });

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

    let content: gpui_kit::Div = match &machines_state {
      LoadState::NotLoaded | LoadState::Loading => render_loading("machines", cx),
      LoadState::Error(e) => {
        let error_msg = e.clone();
        render_error(
          "machines",
          &error_msg,
          |_ev, _window, cx| {
            services::refresh_machines(cx);
          },
          cx,
        )
      }
      LoadState::Loaded => {
        if machines_empty && !is_filtering {
          Self::render_empty(cx)
        } else if machines_empty && is_filtering {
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
          .id("machine-list-scroll")
          .flex_1()
          .min_h_0()
          .overflow_hidden()
          .child(content),
      )
  }
}
