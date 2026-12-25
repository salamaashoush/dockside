use gpui_kit::component::{
  Icon, IconName, IndexPath, Sizable,
  button::{Button, ButtonVariants},
  checkbox::Checkbox,
  h_flex,
  input::{Input, InputState},
  list::{List, ListDelegate, ListEvent, ListItem, ListState},
  menu::{DropdownMenu, PopupMenuItem},
  theme::ActiveTheme,
};
use gpui_kit::{App, Context, Entity, Render, SharedString, Styled, Window, div, prelude::*, px};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{DockerState, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{
  PageHeader, ResourceRow, Tone, empty_state, icon_tile, link_chip, meta_line, render_error, render_loading,
  row_action, search_bar, section_label, status_badge, toolbar_button,
};
use crate::ui::destructive::Destructive;
use dockside_core::docker::{ContainerInfo, ContainerState};

const COMPOSE_PROJECT_LABEL: &str = "com.docker.compose.project";

pub fn container_tone(state: ContainerState) -> Tone {
  match state {
    ContainerState::Running => Tone::Success,
    ContainerState::Paused => Tone::Warning,
    ContainerState::Restarting | ContainerState::Removing => Tone::Info,
    ContainerState::Dead => Tone::Danger,
    ContainerState::Exited | ContainerState::Created | ContainerState::Unknown => Tone::Neutral,
  }
}

/// A run of containers sharing a compose project (`None` = standalone).
struct ContainerGroup {
  project: Option<String>,
  containers: Vec<ContainerInfo>,
}

/// Container list events emitted to parent
pub enum ContainerListEvent {
  Selected(Box<ContainerInfo>),
}

/// Delegate for the container list
pub struct ContainerListDelegate {
  docker_state: Entity<DockerState>,
  search_query: String,
}

impl ContainerListDelegate {
  fn containers<'a>(&self, cx: &'a App) -> &'a Vec<ContainerInfo> {
    &self.docker_state.read(cx).containers
  }

  fn filtered_containers(&self, cx: &App) -> Vec<ContainerInfo> {
    let containers = self.containers(cx);
    if self.search_query.is_empty() {
      return containers.clone();
    }

    let query = self.search_query.to_lowercase();
    containers
      .iter()
      .filter(|c| {
        c.name.to_lowercase().contains(&query)
          || c.image.to_lowercase().contains(&query)
          || c.state.to_string().to_lowercase().contains(&query)
          || c.id.to_lowercase().contains(&query)
      })
      .cloned()
      .collect()
  }

  pub fn set_search_query(&mut self, query: String) {
    self.search_query = query;
  }

  /// Compose projects first (alphabetical), standalone containers last.
  /// Within a group running containers sort ahead of stopped ones.
  fn groups(&self, cx: &App) -> Vec<ContainerGroup> {
    let mut by_project: std::collections::BTreeMap<String, Vec<ContainerInfo>> = std::collections::BTreeMap::new();
    let mut standalone = Vec::new();
    for c in self.filtered_containers(cx) {
      match c.labels.get(COMPOSE_PROJECT_LABEL) {
        Some(project) => by_project.entry(project.clone()).or_default().push(c),
        None => standalone.push(c),
      }
    }
    let sort = |v: &mut Vec<ContainerInfo>| {
      v.sort_by(|a, b| {
        b.state
          .is_running()
          .cmp(&a.state.is_running())
          .then_with(|| a.name.cmp(&b.name))
      });
    };
    let mut groups: Vec<ContainerGroup> = by_project
      .into_iter()
      .map(|(project, mut containers)| {
        sort(&mut containers);
        ContainerGroup {
          project: Some(project),
          containers,
        }
      })
      .collect();
    if !standalone.is_empty() {
      sort(&mut standalone);
      groups.push(ContainerGroup {
        project: None,
        containers: standalone,
      });
    }
    groups
  }

  fn container_at(&self, ix: IndexPath, cx: &App) -> Option<ContainerInfo> {
    self
      .groups(cx)
      .into_iter()
      .nth(ix.section)?
      .containers
      .into_iter()
      .nth(ix.row)
  }
}

impl ListDelegate for ContainerListDelegate {
  type Item = ListItem;

  fn sections_count(&self, cx: &App) -> usize {
    self.groups(cx).len()
  }

  fn items_count(&self, section: usize, cx: &App) -> usize {
    self.groups(cx).get(section).map_or(0, |g| g.containers.len())
  }

  fn render_section_header(
    &mut self,
    section: usize,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<impl IntoElement> {
    let groups = self.groups(cx);
    // A lone standalone group needs no heading.
    if groups.len() == 1 && groups[0].project.is_none() {
      return None;
    }
    let group = groups.get(section)?;
    let label = group.project.clone().unwrap_or_else(|| "Standalone".to_string());
    Some(section_label(label, Some(group.containers.len()), cx))
  }

  fn render_item(
    &mut self,
    ix: IndexPath,
    _window: &mut Window,
    cx: &mut Context<'_, ListState<Self>>,
  ) -> Option<Self::Item> {
    let container = &self.container_at(ix, cx)?;

    // Use global selection as single source of truth
    let global_selection = &self.docker_state.read(cx).selection;
    let is_selected = matches!(global_selection, Selection::Container(c) if c.id == container.id);
    let is_running = container.state.is_running();
    let container_id = container.id.clone();

    let tone = container_tone(container.state);

    // Three-dot menu button
    let id = container_id.clone();
    let container_name = container.name.clone();
    let running = is_running;
    let paused = container.state.is_paused();
    let row = SharedString::from(format!("c-{container_id}"));
    let pin_favorite = crate::state::FavoriteRef::Container {
      id: container_id.clone(),
      name: container.name.clone(),
    };
    let pinned = services::is_favorite(&pin_favorite, cx);
    let domain_url = services::container_url(cx, &container_id);

    let menu_button = Button::new(SharedString::from(format!("{row}-menu")))
      .icon(IconName::Ellipsis)
      .ghost()
      .xsmall()
      .dropdown_menu(move |menu, _window, _cx| {
        let mut menu = menu;
        let id = id.clone();
        let name = container_name.clone();

        if let Some(url) = domain_url.clone() {
          menu = menu.item(
            PopupMenuItem::new("Open in browser")
              .icon(IconName::ExternalLink)
              .on_click(move |_, _, cx| {
                cx.open_url(&url);
              }),
          );
        }

        if running {
          // Running container actions
          menu = menu
            .item(PopupMenuItem::new("Stop").icon(Icon::new(AppIcon::Stop)).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::stop_container(id.clone(), cx);
              }
            }))
            .item(
              PopupMenuItem::new("Restart")
                .icon(Icon::new(AppIcon::Restart))
                .on_click({
                  let id = id.clone();
                  move |_, _, cx| {
                    services::restart_container(id.clone(), cx);
                  }
                }),
            )
            .item(PopupMenuItem::new("Pause").icon(Icon::new(AppIcon::Pause)).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::pause_container(id.clone(), cx);
              }
            }))
            .item(PopupMenuItem::new("Kill…").icon(Icon::new(AppIcon::Kill)).on_click({
              let id = id.clone();
              let name = name.clone();
              move |_, window, cx| {
                Destructive::KillContainer {
                  id: id.clone(),
                  name: name.clone(),
                }
                .request(window, cx);
              }
            }))
            .separator()
            .item(
              PopupMenuItem::new("Terminal")
                .icon(Icon::new(AppIcon::Terminal))
                .on_click({
                  let id = id.clone();
                  move |_, _, cx| {
                    services::open_container_terminal(id.clone(), cx);
                  }
                }),
            )
            .item(PopupMenuItem::new("Logs").icon(Icon::new(AppIcon::Logs)).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::open_container_logs(id.clone(), cx);
              }
            }))
            .item(PopupMenuItem::new("Inspect").icon(IconName::Info).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::open_container_inspect(id.clone(), cx);
              }
            }))
            .item(PopupMenuItem::new("Files").icon(Icon::new(AppIcon::Files)).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::open_container_files(id.clone(), cx);
              }
            }))
            .item(PopupMenuItem::new("Upload File...").icon(IconName::ArrowUp).on_click({
              let id = id.clone();
              move |_, w, cx| {
                crate::ui::containers::prompt_upload_to_container(id.clone(), w, cx);
              }
            }))
            .item(
              PopupMenuItem::new("Download File...")
                .icon(IconName::ArrowDown)
                .on_click({
                  let id = id.clone();
                  move |_, w, cx| {
                    crate::ui::containers::prompt_download_from_container(id.clone(), w, cx);
                  }
                }),
            );
        } else if paused {
          // Paused container actions
          menu = menu
            .item(PopupMenuItem::new("Resume").icon(Icon::new(AppIcon::Play)).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::unpause_container(id.clone(), cx);
              }
            }))
            .item(PopupMenuItem::new("Stop").icon(Icon::new(AppIcon::Stop)).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::stop_container(id.clone(), cx);
              }
            }))
            .item(PopupMenuItem::new("Kill…").icon(Icon::new(AppIcon::Kill)).on_click({
              let id = id.clone();
              let name = name.clone();
              move |_, window, cx| {
                Destructive::KillContainer {
                  id: id.clone(),
                  name: name.clone(),
                }
                .request(window, cx);
              }
            }))
            .separator()
            .item(PopupMenuItem::new("Logs").icon(Icon::new(AppIcon::Logs)).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::open_container_logs(id.clone(), cx);
              }
            }));
        } else {
          // Stopped container actions
          menu = menu
            .item(PopupMenuItem::new("Start").icon(Icon::new(AppIcon::Play)).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::start_container(id.clone(), cx);
              }
            }))
            .item(PopupMenuItem::new("Logs").icon(Icon::new(AppIcon::Logs)).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::open_container_logs(id.clone(), cx);
              }
            }))
            .item(PopupMenuItem::new("Inspect").icon(IconName::Info).on_click({
              let id = id.clone();
              move |_, _, cx| {
                services::open_container_inspect(id.clone(), cx);
              }
            }));
        }

        // Common actions for all states
        let pin_label = if pinned {
          "Unpin from Dashboard"
        } else {
          "Pin to Dashboard"
        };
        let pin_ref = pin_favorite.clone();
        menu = menu
          .separator()
          .item(
            PopupMenuItem::new(pin_label)
              .icon(IconName::Star)
              .on_click(move |_, _, cx| {
                services::toggle_favorite(pin_ref.clone(), cx);
              }),
          )
          .separator()
          .item(PopupMenuItem::new("Rename").icon(Icon::new(AppIcon::Edit)).on_click({
            let id = id.clone();
            let name = name.clone();
            move |_, _, cx| {
              services::request_rename_container(id.clone(), name.clone(), cx);
            }
          }))
          .item(
            PopupMenuItem::new("Commit to Image")
              .icon(Icon::new(AppIcon::Copy))
              .on_click({
                let id = id.clone();
                let name = name.clone();
                move |_, _, cx| {
                  services::request_commit_container(id.clone(), name.clone(), cx);
                }
              }),
          )
          .item(PopupMenuItem::new("Export").icon(IconName::ExternalLink).on_click({
            let id = id.clone();
            let name = name.clone();
            move |_, _, cx| {
              services::request_export_container(id.clone(), name.clone(), cx);
            }
          }))
          .separator()
          .item(PopupMenuItem::new("Delete…").icon(Icon::new(AppIcon::Trash)).on_click({
            let id = id.clone();
            let name = name.clone();
            move |_, window, cx| {
              Destructive::DeleteContainer {
                id: id.clone(),
                name: name.clone(),
              }
              .request(window, cx);
            }
          }));

        menu
      });

    // Checkbox for bulk selection — selection set lives on DockerState so
    // the menu closure can mutate it without holding a list-entity ref.
    let checked = self.docker_state.read(cx).is_bulk_container_selected(&container_id);
    let cb_id = container_id.clone();
    let checkbox = Checkbox::new(SharedString::from(format!("{row}-cb")))
      .checked(checked)
      .on_click(move |_, _, cx| {
        services::toggle_container_bulk_selection(&cb_id, cx);
      });

    let ports: Vec<(String, Option<String>)> = {
      let mut seen = std::collections::BTreeSet::new();
      container
        .ports
        .iter()
        .filter_map(|p| p.public_port.map(|public| (public, p.private_port, p.protocol.clone())))
        .filter(|(public, _, _)| seen.insert(*public))
        .map(|(public, private, proto)| {
          let label = format!("{public}:{private}");
          let url = (proto == "tcp").then(|| format!("http://localhost:{public}"));
          (label, url)
        })
        .collect()
    };

    let quick_action = if is_running {
      let id = container_id.clone();
      row_action(
        SharedString::from(format!("{row}-stop")),
        Icon::new(AppIcon::Stop),
        "Stop",
      )
      .on_click(move |_, _, cx| {
        cx.stop_propagation();
        services::stop_container(id.clone(), cx);
      })
    } else if paused {
      let id = container_id.clone();
      row_action(
        SharedString::from(format!("{row}-resume")),
        Icon::new(AppIcon::Play),
        "Resume",
      )
      .on_click(move |_, _, cx| {
        cx.stop_propagation();
        services::unpause_container(id.clone(), cx);
      })
    } else {
      let id = container_id.clone();
      row_action(
        SharedString::from(format!("{row}-start")),
        Icon::new(AppIcon::Play),
        "Start",
      )
      .on_click(move |_, _, cx| {
        cx.stop_propagation();
        services::start_container(id.clone(), cx);
      })
    };

    let mut row_el = ResourceRow::new(container.name.clone())
      .leading(div().flex_shrink_0().child(checkbox))
      .leading(icon_tile(Icon::new(AppIcon::Container), tone, cx))
      .meta(meta_line([container.image.clone(), container.status.clone()], cx));
    for (i, (label, url)) in ports.into_iter().enumerate().take(3) {
      row_el = match url {
        Some(url) => row_el.title_suffix(link_chip(SharedString::from(format!("{row}-port-{i}")), label, url, cx)),
        None => row_el.title_suffix(crate::ui::components::meta_chip(label, cx)),
      };
    }
    let row_el = row_el
      .trailing(status_badge(container.state.to_string(), tone, cx))
      .trailing(quick_action)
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

/// Self-contained container list component
pub struct ContainerList {
  docker_state: Entity<DockerState>,
  list_state: Entity<ListState<ContainerListDelegate>>,
  search_input: Option<Entity<InputState>>,
  search_visible: bool,
  search_query: String,
}

impl ContainerList {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    let delegate = ContainerListDelegate {
      docker_state: docker_state.clone(),
      search_query: String::new(),
    };

    let list_state = cx.new(|cx| ListState::new(delegate, window, cx));

    // Subscribe to list events
    cx.subscribe(&list_state, |_this, state, event: &ListEvent, cx| match event {
      ListEvent::Select(ix) | ListEvent::Confirm(ix) => {
        if let Some(container) = state.read(cx).delegate().container_at(*ix, cx) {
          cx.emit(ContainerListEvent::Selected(Box::new(container)));
        }
      }
      ListEvent::Cancel => {}
    })
    .detach();

    // Subscribe to docker state changes to refresh list
    cx.subscribe(&docker_state, |this, _state, event: &StateChanged, cx| {
      if matches!(event, StateChanged::ContainersUpdated | StateChanged::SelectionChanged) {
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
      let input_state = cx.new(|cx| InputState::new(window, cx).placeholder("Search containers..."));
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
      // Clear search when hiding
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
      Icon::new(AppIcon::Container),
      "No containers yet",
      "Run a container from an image, or start a compose project. Containers you create from the CLI show up here too.",
      vec![
        Button::new("empty-create")
          .label("Run a container")
          .icon(Icon::new(AppIcon::Plus))
          .primary()
          .small()
          .on_click(|_, window, cx| crate::ui::dialogs::open_create_container_dialog(window, cx))
          .into_any_element(),
        Button::new("empty-copy")
          .label("Copy docker run -d nginx")
          .icon(IconName::Copy)
          .ghost()
          .small()
          .on_click(|_, _, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("docker run -d nginx".to_string()));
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
      format!("No containers match \"{}\".", self.search_query),
      Vec::new(),
      cx,
    )
  }
}

impl gpui_kit::EventEmitter<ContainerListEvent> for ContainerList {}

impl Render for ContainerList {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let state = self.docker_state.read(cx);
    let total_count = state.containers.len();
    let running_count = state.containers.iter().filter(|c| c.state.is_running()).count();
    let containers_state = state.containers_state.clone();

    // Get filtered count
    let filtered_count = self.list_state.read(cx).delegate().filtered_containers(cx).len();
    let is_filtering = !self.search_query.is_empty();
    let containers_empty = filtered_count == 0;

    let subtitle = match &containers_state {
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

    let colors = cx.theme().colors;
    let search_visible = self.search_visible;

    // Ensure search input exists if visible and sync query
    if search_visible {
      self.ensure_search_input(window, cx);
      self.sync_search_query(cx);
    }

    let toolbar = PageHeader::new("Containers")
      .subtitle(subtitle)
      .action(
        toolbar_button("search", Icon::new(AppIcon::Search), "Search", search_visible).on_click(cx.listener(
          |this, _ev, window, cx| {
            this.toggle_search(window, cx);
          },
        )),
      )
      .action(
        Button::new("container-create")
          .label("Run")
          .icon(Icon::new(AppIcon::Plus))
          .primary()
          .small()
          .on_click(|_, window, cx| crate::ui::dialogs::open_create_container_dialog(window, cx)),
      );

    // Bulk selection toolbar — visible when ≥1 container ticked.
    let bulk_count = self.docker_state.read(cx).selected_container_ids.len();
    let bulk_bar = (bulk_count > 0).then(|| {
      h_flex()
        .w_full()
        .px(px(12.))
        .py(px(6.))
        .gap(px(8.))
        .items_center()
        .bg(colors.sidebar)
        .border_b_1()
        .border_color(colors.border)
        .child(
          div()
            .flex_1()
            .text_xs()
            .text_color(colors.muted_foreground)
            .child(format!("{bulk_count} selected")),
        )
        .child(
          Button::new("bulk-clear")
            .label("Clear")
            .ghost()
            .xsmall()
            .on_click(|_, _, cx| services::clear_container_bulk_selection(cx)),
        )
        .child(
          Button::new("bulk-actions")
            .label("Actions")
            .icon(IconName::Ellipsis)
            .primary()
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
              menu
                .item(
                  PopupMenuItem::new("Start")
                    .icon(Icon::new(AppIcon::Play))
                    .on_click(|_, _, cx| {
                      services::bulk_action_containers("start", cx);
                    }),
                )
                .item(
                  PopupMenuItem::new("Stop")
                    .icon(Icon::new(AppIcon::Stop))
                    .on_click(|_, _, cx| {
                      services::bulk_action_containers("stop", cx);
                    }),
                )
                .item(
                  PopupMenuItem::new("Restart")
                    .icon(Icon::new(AppIcon::Restart))
                    .on_click(|_, _, cx| {
                      services::bulk_action_containers("restart", cx);
                    }),
                )
                .separator()
                .item(
                  PopupMenuItem::new("Delete…")
                    .icon(Icon::new(AppIcon::Trash))
                    .on_click(move |_, window, cx| {
                      Destructive::DeleteSelectedContainers { count: bulk_count }.request(window, cx);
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

    let content: gpui_kit::Div = match &containers_state {
      LoadState::NotLoaded | LoadState::Loading => render_loading("containers", cx),
      LoadState::Error(e) => {
        let error_msg = e.clone();
        render_error(
          "containers",
          &error_msg,
          |_ev, _window, cx| {
            services::refresh_containers(cx);
          },
          cx,
        )
      }
      LoadState::Loaded => {
        if containers_empty && !is_filtering {
          Self::render_empty(cx)
        } else if containers_empty && is_filtering {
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
      .children(bulk_bar)
      .children(search_bar)
      .child(
        div()
          .id("container-list-scroll")
          .flex_1()
          .min_h_0()
          .overflow_hidden()
          .child(content),
      )
  }
}
