use gpui_kit::component::{
  Disableable, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex,
  menu::{DropdownMenu, PopupMenuItem},
  scroll::ScrollableElement,
  theme::ActiveTheme,
  v_flex,
};
use gpui_kit::{Context, Entity, Render, SharedString, Styled, Window, div, prelude::*, px};
use std::collections::{HashMap, HashSet};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{DockerState, StateChanged, docker_state};
use crate::ui::components::{
  PageHeader, Tone, empty_state, icon_tile, link_chip, meta_chip, meta_line, row_action, status_badge, status_dot,
  toolbar_button,
};
use crate::ui::destructive::Destructive;
use dockside_core::docker::{ComposeProject, ComposeService, ContainerInfo, extract_compose_projects};

/// Docker Compose projects view
pub struct ComposeView {
  docker_state: Entity<DockerState>,
  /// Projects the user folded; everything else shows its services.
  collapsed_projects: HashSet<String>,
  /// Set of projects with YAML viewer open
  yaml_visible: HashSet<String>,
  /// Loaded YAML content per project keyed by project name. `None`
  /// means we tried to load and failed (file missing / read error)
  /// — the UI shows the error string instead of waiting forever.
  yaml_cache: HashMap<String, Result<String, String>>,
}

impl ComposeView {
  pub fn new(_window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    // Subscribe to state changes
    cx.subscribe(&docker_state, |_this, _state, event: &StateChanged, cx| {
      if let StateChanged::ContainersUpdated = event {
        cx.notify();
      }
    })
    .detach();

    Self {
      docker_state,
      collapsed_projects: HashSet::new(),
      yaml_visible: HashSet::new(),
      yaml_cache: HashMap::new(),
    }
  }

  fn toggle_project(&mut self, project_name: &str, cx: &mut Context<'_, Self>) {
    if !self.collapsed_projects.remove(project_name) {
      self.collapsed_projects.insert(project_name.to_string());
    }
    cx.notify();
  }

  /// Toggle the YAML viewer for `project_name` and trigger a
  /// background read of `path` on first open. Subsequent toggles
  /// reuse `yaml_cache`.
  fn toggle_yaml(&mut self, project_name: &str, path: Option<String>, cx: &mut Context<'_, Self>) {
    if self.yaml_visible.contains(project_name) {
      self.yaml_visible.remove(project_name);
      cx.notify();
      return;
    }
    self.yaml_visible.insert(project_name.to_string());
    if !self.yaml_cache.contains_key(project_name)
      && let Some(path) = path
    {
      let project_owned = project_name.to_string();
      cx.spawn(async move |this, cx| {
        let result = cx
          .background_executor()
          .spawn(async move { std::fs::read_to_string(&path).map_err(|e| format!("read {path}: {e}")) })
          .await;
        cx.update(|cx| {
          if let Some(this) = this.upgrade() {
            this.update(cx, |this, cx| {
              this.yaml_cache.insert(project_owned, result);
              cx.notify();
            });
          }
        });
      })
      .detach();
    }
    cx.notify();
  }

  fn render_empty(cx: &Context<'_, Self>) -> gpui_kit::Div {
    empty_state(
      Icon::new(AppIcon::Compose),
      "No compose projects running",
      "Run docker compose up in a project directory. Projects appear here grouped by name, with their services, ports and YAML.",
      Vec::new(),
      cx,
    )
  }

  fn render_project(
    &self,
    project: &ComposeProject,
    containers: &HashMap<String, ContainerInfo>,
    cx: &mut Context<'_, Self>,
  ) -> impl IntoElement {
    let colors = cx.theme().colors;
    let name = project.name.clone();
    let is_expanded = !self.collapsed_projects.contains(&name);
    let yaml_path = project.config_files.first().cloned();
    let yaml_visible = self.yaml_visible.contains(&name);
    let yaml_content = self.yaml_cache.get(&name).cloned();
    let wdir = project.working_dir.clone();
    let files = project.config_files.clone();

    let tone = if project.is_all_running() {
      Tone::Success
    } else if project.is_all_stopped() {
      Tone::Neutral
    } else {
      Tone::Warning
    };
    let status_label = if project.is_all_running() {
      "Running".to_string()
    } else if project.is_all_stopped() {
      "Stopped".to_string()
    } else {
      project.status_display()
    };
    let location = project
      .working_dir
      .as_deref()
      .map(|d| {
        dirs::home_dir()
          .and_then(|h| d.strip_prefix(h.to_str()?).map(|rest| format!("~{rest}")))
          .unwrap_or_else(|| d.to_string())
      })
      .unwrap_or_default();
    let services_label = match project.container_count() {
      1 => "1 service".to_string(),
      n => format!("{n} services"),
    };

    let start_stop = if project.is_all_running() {
      let (n, w, f) = (name.clone(), wdir.clone(), files.clone());
      row_action(
        SharedString::from(format!("compose-stop-{name}")),
        Icon::new(AppIcon::Stop),
        "Stop project",
      )
      .on_click(move |_, _, cx| {
        cx.stop_propagation();
        services::compose_down(n.clone(), w.clone(), f.clone(), cx);
      })
    } else {
      let (n, w, f) = (name.clone(), wdir.clone(), files.clone());
      row_action(
        SharedString::from(format!("compose-up-{name}")),
        Icon::new(AppIcon::Play),
        "Start project",
      )
      .on_click(move |_, _, cx| {
        cx.stop_propagation();
        services::compose_up(n.clone(), w.clone(), f.clone(), cx);
      })
    };
    let restart = {
      let (n, w, f) = (name.clone(), wdir.clone(), files.clone());
      row_action(
        SharedString::from(format!("compose-restart-{name}")),
        Icon::new(AppIcon::Restart),
        "Restart project",
      )
      .on_click(move |_, _, cx| {
        cx.stop_propagation();
        services::compose_restart(n.clone(), w.clone(), f.clone(), cx);
      })
    };
    let yaml_toggle = Button::new(SharedString::from(format!("yaml-{name}")))
      .label("YAML")
      .icon(Icon::new(AppIcon::Files))
      .xsmall()
      .when(yaml_visible, Button::primary)
      .when(!yaml_visible, ButtonVariants::ghost)
      .disabled(yaml_path.is_none())
      .on_click(cx.listener({
        let path = yaml_path.clone();
        let name = name.clone();
        move |this, _ev, _window, cx| {
          cx.stop_propagation();
          this.toggle_yaml(&name, path.clone(), cx);
        }
      }));
    let menu = Button::new(SharedString::from(format!("compose-menu-{name}")))
      .icon(IconName::Ellipsis)
      .xsmall()
      .ghost()
      .dropdown_menu({
        let (n, w, f) = (name.clone(), wdir.clone(), files.clone());
        move |menu, _window, _cx| {
          let (n_down, w_down, f_down) = (n.clone(), w.clone(), f.clone());
          let (n_watch, w_watch, f_watch) = (n.clone(), w.clone(), f.clone());
          let folder = w.clone();
          menu
            .item(
              PopupMenuItem::new("Watch for changes")
                .icon(Icon::new(AppIcon::Refresh))
                .on_click(move |_, window, cx| {
                  crate::ui::dialogs::open_compose_watch_dialog(
                    n_watch.clone(),
                    w_watch.clone(),
                    f_watch.clone(),
                    window,
                    cx,
                  );
                }),
            )
            .when_some(folder, |menu, dir| {
              menu.item(
                PopupMenuItem::new("Reveal project folder")
                  .icon(Icon::new(AppIcon::Files))
                  .on_click(move |_, _, cx| cx.reveal_path(std::path::Path::new(&dir))),
              )
            })
            .separator()
            .item(
              PopupMenuItem::new("Take down…")
                .icon(Icon::new(AppIcon::Trash))
                .on_click(move |_, window, cx| {
                  Destructive::ComposeDown {
                    project: n_down.clone(),
                    working_dir: w_down.clone(),
                    config_files: f_down.clone(),
                  }
                  .request(window, cx);
                }),
            )
        }
      });

    let header = h_flex()
      .id(SharedString::from(format!("project-{name}")))
      .w_full()
      .px(px(12.))
      .py(px(10.))
      .gap(px(12.))
      .items_center()
      .cursor_pointer()
      .rounded_t(px(10.))
      .when(!is_expanded, |el| el.rounded_b(px(10.)))
      .hover(|el| el.bg(colors.list_hover))
      .on_click(cx.listener({
        let name = name.clone();
        move |this, _ev, _window, cx| this.toggle_project(&name, cx)
      }))
      .child(
        Icon::new(if is_expanded {
          AppIcon::ChevronDown
        } else {
          AppIcon::ChevronRight
        })
        .size(px(14.))
        .text_color(colors.muted_foreground),
      )
      .child(icon_tile(Icon::new(AppIcon::Compose), tone, cx))
      .child(
        v_flex()
          .flex_1()
          .min_w_0()
          .gap(px(2.))
          .child(
            div()
              .text_sm()
              .font_weight(gpui_kit::FontWeight::SEMIBOLD)
              .text_color(colors.foreground)
              .truncate()
              .child(name.clone()),
          )
          .child(meta_line([services_label, location], cx)),
      )
      .child(
        h_flex()
          .flex_shrink_0()
          .gap(px(8.))
          .items_center()
          .child(status_badge(status_label, tone, cx))
          .child(start_stop)
          .child(restart)
          .child(yaml_toggle)
          .child(menu),
      );

    let services: Vec<gpui_kit::AnyElement> = if is_expanded {
      project
        .services
        .iter()
        .map(|service| Self::render_service(service, containers.get(&service.container_id), cx).into_any_element())
        .collect()
    } else {
      Vec::new()
    };

    v_flex()
      .w_full()
      .rounded(px(10.))
      .border_1()
      .border_color(colors.border)
      .bg(colors.sidebar.opacity(0.4))
      .child(header)
      .when(is_expanded, |el| {
        el.child(
          v_flex()
            .w_full()
            .border_t_1()
            .border_color(colors.border)
            .py(px(4.))
            .children(services),
        )
      })
      .when(is_expanded && yaml_visible, move |el| {
        el.child(Self::render_yaml_block(yaml_path.as_deref(), yaml_content, cx))
      })
  }

  fn render_yaml_block(
    yaml_path: Option<&str>,
    yaml_content: Option<Result<String, String>>,
    cx: &mut Context<'_, Self>,
  ) -> impl IntoElement {
    let colors = cx.theme().colors;
    let header_text = yaml_path.map_or_else(|| "compose YAML".to_string(), str::to_string);
    let body: gpui_kit::AnyElement = match yaml_content {
      Some(Ok(text)) => div()
        .w_full()
        .max_h(px(360.))
        .overflow_y_scrollbar()
        .p(px(12.))
        .font_family(cx.theme().mono_font_family.clone())
        .text_xs()
        .text_color(colors.foreground)
        .child(text)
        .into_any_element(),
      Some(Err(err)) => div()
        .p(px(12.))
        .text_xs()
        .text_color(colors.danger)
        .child(err)
        .into_any_element(),
      None => div()
        .p(px(12.))
        .text_xs()
        .text_color(colors.muted_foreground)
        .child("Loading...")
        .into_any_element(),
    };
    v_flex()
      .w_full()
      .pl(px(56.))
      .pr(px(16.))
      .py(px(8.))
      .gap(px(4.))
      .child(div().text_xs().text_color(colors.muted_foreground).child(header_text))
      .child(
        div()
          .w_full()
          .bg(colors.background)
          .rounded(px(6.))
          .border_1()
          .border_color(colors.border)
          .child(body),
      )
  }

  fn render_service(
    service: &ComposeService,
    container: Option<&ContainerInfo>,
    cx: &mut Context<'_, Self>,
  ) -> impl IntoElement {
    let colors = cx.theme().colors;
    let tone = crate::ui::containers::container_tone(service.state);
    let status_text = container.map_or_else(|| service.state.to_string(), |c| c.status.clone());
    let mut ports: Vec<(u16, u16, bool)> = container
      .map(|c| {
        c.ports
          .iter()
          .filter_map(|p| {
            p.public_port
              .map(|public| (public, p.private_port, p.protocol == "tcp"))
          })
          .collect()
      })
      .unwrap_or_default();
    ports.sort_unstable();
    ports.dedup_by_key(|p| p.0);
    let id = service.container_id.clone();

    h_flex()
      .id(SharedString::from(format!("service-{}", service.container_id)))
      .w_full()
      .min_h(px(40.))
      .pl(px(54.))
      .pr(px(12.))
      .gap(px(10.))
      .items_center()
      .cursor_pointer()
      .hover(|el| el.bg(colors.list_hover))
      .on_click(move |_ev, _window, cx| {
        services::open_container(&id, cx);
      })
      .child(status_dot(tone, cx))
      .child(
        div()
          .w(px(160.))
          .flex_shrink_0()
          .text_sm()
          .text_color(colors.foreground)
          .truncate()
          .child(service.name.clone()),
      )
      .child(
        div()
          .flex_1()
          .min_w_0()
          .child(meta_line([service.image.clone(), status_text], cx)),
      )
      .children(
        ports
          .into_iter()
          .take(3)
          .enumerate()
          .map(|(i, (public, private, tcp))| {
            let label = format!("{public}:{private}");
            if tcp {
              link_chip(
                SharedString::from(format!("svc-port-{}-{i}", service.container_id)),
                label,
                format!("http://localhost:{public}"),
                cx,
              )
              .into_any_element()
            } else {
              meta_chip(label, cx).into_any_element()
            }
          }),
      )
  }
}

impl Render for ComposeView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let colors = cx.theme().colors;

    let containers = self.docker_state.read(cx).containers.clone();
    let projects = extract_compose_projects(&containers);
    let by_id: HashMap<String, ContainerInfo> = containers.into_iter().map(|c| (c.id.clone(), c)).collect();
    let running = projects.iter().filter(|p| !p.is_all_stopped()).count();
    let subtitle = match projects.len() {
      0 => "No projects".to_string(),
      1 => format!("1 project · {running} running"),
      n => format!("{n} projects · {running} running"),
    };

    let header = PageHeader::new("Compose").subtitle(subtitle).action(
      toolbar_button("compose-refresh", Icon::new(AppIcon::Refresh), "Refresh", false)
        .on_click(|_, _, cx| services::refresh_containers(cx)),
    );

    let content = if projects.is_empty() {
      Self::render_empty(cx).into_any_element()
    } else {
      v_flex()
        .w_full()
        .p(px(16.))
        .gap(px(12.))
        .children(
          projects
            .iter()
            .map(|project| self.render_project(project, &by_id, cx).into_any_element()),
        )
        .into_any_element()
    };

    v_flex().size_full().bg(colors.background).child(header).child(
      div()
        .id("compose-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .child(content),
    )
  }
}
