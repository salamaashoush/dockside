use std::rc::Rc;

use dockside_core::docker::{COMPOSE_PROJECT_LABEL, ComposeProject, ContainerInfo, extract_compose_projects};
use gpui_kit::component::{
  ActiveTheme, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{App, Context, PathPromptOptions, Render, SharedString, Subscription, Window, div, prelude::*};

use super::containers::{container_status, published_ports};
use super::copy_action;
use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{Tone, link_chip, meta_chip, status_dot};
use crate::ui::destructive::Destructive;
use crate::ui::dialogs;
use crate::ui::resource::{
  Action, BulkAction, Cell, ColumnSpec, Create, Fact, Item, LogRequest, LogsPane, Noun, Pane, Resource, Section,
  TextPane, pane_scroll,
};

fn find(name: &str, cx: &App) -> Option<ComposeProject> {
  extract_compose_projects(&docker_state(cx).read(cx).containers)
    .into_iter()
    .find(|project| project.name == name)
}

fn service_names(project: &ComposeProject) -> Vec<SharedString> {
  // A scaled service has several containers.
  let mut names: Vec<SharedString> = project.services.iter().map(|s| s.name.clone().into()).collect();
  names.dedup();
  names
}

/// The folder, with the home directory shortened.
fn location(project: &ComposeProject) -> Option<String> {
  let dir = project.working_dir.as_deref()?;
  let home = dirs::home_dir()?;
  Some(match std::path::Path::new(dir).strip_prefix(&home) {
    Ok(rest) => format!("~/{}", rest.display()),
    Err(_) => dir.to_string(),
  })
}

fn for_each(ids: Vec<String>, act: fn(ComposeProject, &mut App), cx: &mut App) {
  for id in ids {
    if let Some(project) = find(&id, cx) {
      act(project, cx);
    }
  }
}

fn open_file(_: &mut Window, cx: &mut App) {
  let files = cx.prompt_for_paths(PathPromptOptions {
    files: true,
    directories: false,
    multiple: false,
    prompt: Some("Start".into()),
  });
  cx.spawn(async move |cx| {
    if let Ok(Ok(Some(files))) = files.await
      && let Some(file) = files.into_iter().next()
    {
      cx.update(|cx| services::compose_open(file, cx));
    }
  })
  .detach();
}

impl Resource for ComposeProject {
  const NOUN: Noun = Noun {
    one: "project",
    many: "projects",
  };
  const ICON: AppIcon = AppIcon::Compose;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 200.),
    ColumnSpec::new("status", "Status", 150.),
    ColumnSpec::new("services", "Services", 280.).secondary(),
    ColumnSpec::new("location", "Folder", 280.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info, DetailTab::Services, DetailTab::Logs, DetailTab::Yaml];
  const CREATE: Option<Create> = Some(Create {
    label: "Open Compose file…",
    open: open_file,
  });

  fn id(&self) -> SharedString {
    self.name.clone().into()
  }

  fn title(&self) -> SharedString {
    self.name.clone().into()
  }

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      "name" => Cell::Name(self.name.clone().into()),
      "status" => {
        let (label, tone) = self.status().unwrap_or_default();
        Cell::Status(label, tone)
      }
      "services" => Cell::text(service_names(self).join(", ")),
      _ => Cell::text(location(self).unwrap_or_default()),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some(if self.is_all_running() {
      ("Running".into(), Tone::Success)
    } else if self.is_all_stopped() {
      ("Stopped".into(), Tone::Neutral)
    } else {
      (self.status_display().into(), Tone::Warning)
    })
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    let folder = self.working_dir.clone().map(std::path::PathBuf::from);
    let place = Fact::optional("Folder", self.working_dir.clone());
    let place = match folder.filter(|folder| folder.is_dir()) {
      Some(folder) => place.opens(move |cx| cx.reveal_path(&folder)),
      None => place,
    };
    let files = self.config_files.iter().map(|file| {
      let item = Item::new(AppIcon::Files, file.clone());
      let path = std::path::PathBuf::from(file);
      if path.is_file() {
        item.opens(move |cx| cx.open_with_system(&path))
      } else {
        item.badge("Not on this computer", Tone::Neutral)
      }
    });
    let members = super::container_items(cx, |container| {
      container.labels.get(COMPOSE_PROJECT_LABEL) == Some(&self.name)
    });
    vec![
      Section::Facts(vec![Fact::new("Containers", self.status_display()), place]),
      Section::Items("Containers", members),
      Section::Items("Files", files.collect()),
    ]
  }

  fn actions(&self, _cx: &App) -> Vec<Action> {
    let act = |label: &'static str, icon: AppIcon, run: fn(ComposeProject, &mut App)| {
      let project = self.clone();
      Action::new(label, icon, move |_, cx| run(project.clone(), cx))
    };
    let mut actions = Vec::new();
    if !self.is_all_running() {
      actions.push(act("Start", AppIcon::Play, services::compose_up).prominent());
    }
    if !self.is_all_stopped() {
      actions.push(act("Stop", AppIcon::Stop, services::compose_stop).prominent());
      actions.push(act("Restart", AppIcon::Restart, services::compose_restart).prominent());
    }
    actions.push(act("Pull and update", AppIcon::Refresh, services::compose_update));
    let project = self.clone();
    actions.push(Action::new("Watch for changes…", IconName::Eye, move |window, cx| {
      dialogs::open_compose_watch_dialog(project.clone(), window, cx);
    }));
    if let Some(dir) = self.working_dir.clone() {
      actions.push(Action::new("Show folder", AppIcon::Files, move |_, cx| {
        cx.reveal_path(std::path::Path::new(&dir));
      }));
    }
    actions.push(copy_action("Copy name", self.name.clone()));
    let project = self.name.clone();
    actions.push(
      Action::new("Take down…", AppIcon::Trash, move |window, cx| {
        Destructive::ComposeDown {
          project: project.clone(),
        }
        .request(window, cx);
      })
      .destructive(),
    );
    actions
  }

  fn bulk_actions() -> Vec<BulkAction> {
    vec![
      BulkAction::new("Start", AppIcon::Play, |ids, _, cx| {
        for_each(ids, services::compose_up, cx);
      }),
      BulkAction::new("Stop", AppIcon::Stop, |ids, _, cx| {
        for_each(ids, services::compose_stop, cx);
      }),
      BulkAction::new("Restart", AppIcon::Restart, |ids, _, cx| {
        for_each(ids, services::compose_restart, cx);
      }),
    ]
  }

  fn collection_note(cx: &App) -> Option<String> {
    let running = Self::all(cx).iter().filter(|project| !project.is_all_stopped()).count();
    Some(format!("{running} running"))
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    match tab {
      DetailTab::Services => Some(Pane::new(cx.new(|cx| ServicesPane {
        project: self.name.clone(),
        _state: cx.subscribe(&docker_state(cx), |_, _, _, cx| cx.notify()),
      }))),
      DetailTab::Logs => {
        let project = self.clone();
        let mut sources = vec![SharedString::from(ALL_SERVICES)];
        sources.extend(service_names(self));
        let start = Rc::new(move |request: LogRequest, stream, cx: &mut App| {
          let service = request
            .source
            .filter(|source| source != ALL_SERVICES)
            .map(|source| source.to_string());
          services::follow_compose_logs(project.clone(), service, request.timestamps, stream, cx)
        });
        Some(LogsPane::open(sources, false, start, cx))
      }
      DetailTab::Yaml => {
        let files = self.config_files.clone();
        let load = move |cx: &mut App| {
          let files = files.clone();
          cx.background_executor().spawn(async move { read_files(&files) })
        };
        Some(TextPane::open("yaml", load, window, cx))
      }
      _ => None,
    }
  }

  fn all(cx: &App) -> Vec<Self> {
    extract_compose_projects(&docker_state(cx).read(cx).containers)
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).containers_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_containers(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Project(name) => Some(name.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |project| Selection::Project(project.name.clone()));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::ContainersUpdated | StateChanged::SelectionChanged | StateChanged::ViewChanged
    )
  }
}

const ALL_SERVICES: &str = "All services";

/// The project's files, one after another in the order Compose applies them.
fn read_files(files: &[String]) -> anyhow::Result<String> {
  use anyhow::Context as _;
  anyhow::ensure!(!files.is_empty(), "The containers don't say which file they came from.");
  let mut text = String::new();
  for file in files {
    let contents = std::fs::read_to_string(file).with_context(|| format!("Reading {file}"))?;
    if files.len() > 1 {
      text.extend(["# ", file.as_str(), "\n"]);
    }
    text.push_str(&contents);
    if !text.ends_with('\n') {
      text.push('\n');
    }
  }
  Ok(text)
}

/// The project's containers, each opening its own page.
struct ServicesPane {
  project: String,
  _state: Subscription,
}

fn service_row(name: &str, container: &ContainerInfo, cx: &App) -> impl IntoElement + use<> {
  let theme = cx.theme();
  let (status, tone) = container_status(container);
  let is_running = container.state.is_running();
  let (label, icon) = if is_running {
    ("Stop", AppIcon::Stop)
  } else {
    ("Start", AppIcon::Play)
  };
  let (opened, toggled) = (container.id.clone(), container.id.clone());
  h_flex()
    .id(SharedString::from(format!("service-{}", container.id)))
    .gap_2()
    .px_2()
    .py_1p5()
    .rounded(theme.radius)
    .hover(|el| el.bg(theme.list_hover))
    .child(status_dot(tone, cx))
    .child(
      v_flex()
        .flex_1()
        .min_w_0()
        .child(div().truncate().text_sm().child(name.to_string()))
        .child(
          div()
            .truncate()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(container.image.clone()),
        ),
    )
    .children(published_ports(container).into_iter().map(|(public, private, is_tcp)| {
      let label = format!("{public}:{private}");
      if is_tcp {
        let id = SharedString::from(format!("port-{}-{public}", container.id));
        link_chip(id, label, format!("http://localhost:{public}"), cx).into_any_element()
      } else {
        meta_chip(label, cx).into_any_element()
      }
    }))
    .child(div().text_sm().text_color(theme.muted_foreground).child(status))
    .child(
      Button::new(SharedString::from(format!("toggle-{}", container.id)))
        .icon(icon)
        .ghost()
        .small()
        .tooltip(format!("{label} {name}"))
        .on_click(move |_, _, cx| {
          cx.stop_propagation();
          if is_running {
            services::stop_container(toggled.clone(), cx);
          } else {
            services::start_container(toggled.clone(), cx);
          }
        }),
    )
    .on_click(move |_, _, cx| services::open_container(&opened, cx))
}

impl Render for ServicesPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let containers = &docker_state(cx).read(cx).containers;
    let project = find(&self.project, cx);
    let rows: Vec<_> = project
      .iter()
      .flat_map(|project| &project.services)
      .filter_map(|service| {
        let container = containers.iter().find(|c| c.id == service.container_id)?;
        Some(service_row(&service.name, container, cx))
      })
      .collect();
    div()
      .size_full()
      .child(pane_scroll("services", v_flex().children(rows)))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn several_files_are_shown_with_their_names() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ["compose.yaml", "override.yaml"].map(|name| {
      let path = dir.path().join(name);
      std::fs::write(&path, format!("name: {name}")).unwrap();
      path.display().to_string()
    });
    assert_eq!(read_files(&paths[..1]).unwrap(), "name: compose.yaml\n");
    let both = read_files(&paths).unwrap();
    assert_eq!(both.matches("# ").count(), 2);
    assert!(read_files(&[]).is_err());
    assert!(read_files(&["/nonexistent.yaml".into()]).is_err());
  }
}
