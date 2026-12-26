use std::rc::Rc;
use std::time::Duration;

use dockside_core::docker::{
  COMPOSE_PROJECT_LABEL, ContainerExtras, ContainerHealth, ContainerInfo, ContainerState, ContainerStats,
  HealthLogEntry, StatsRate, StatsSampler, format_bytes, format_rate, readable_output,
};
use dockside_core::files::FileEntry;
use dockside_core::time::format_span;
use gpui_kit::component::{ActiveTheme, Icon, IconName};
use gpui_kit::{App, Context, Render, SharedString, Subscription, Task, Window, div, prelude::*};

use jiff::Timestamp;

use super::{container_dialogs, copy_action, created_cell, pin_action};
use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, FavoriteRef, LoadState, Selection, StateChanged, docker_state, settings_state};
use crate::terminal::TerminalSessionType;
use crate::ui::components::{ProcessView, Tone, render_loading};
use crate::ui::destructive::Destructive;
use crate::ui::resource::{
  Action, BulkAction, Cell, ColumnSpec, Create, Fact, FileSource, FilesPane, History, Item, LogRequest, LogsPane, Noun,
  Pane, Resource, Section, ShellPane, StartShell, TextPane, delete_ticked, message, pane_scroll, stat_card, stat_cards,
};

fn container_tone(state: ContainerState) -> Tone {
  match state {
    ContainerState::Running => Tone::Success,
    ContainerState::Paused => Tone::Warning,
    ContainerState::Restarting | ContainerState::Removing => Tone::Info,
    ContainerState::Dead => Tone::Danger,
    ContainerState::Exited | ContainerState::Created | ContainerState::Unknown => Tone::Neutral,
  }
}

/// The state, or what the engine's description adds to it: failing health
/// checks, and an exit that wasn't clean.
fn describe_state(state: ContainerState, description: &str) -> (String, Tone) {
  if state.is_running() {
    if description.contains("(unhealthy)") {
      return ("Unhealthy".into(), Tone::Danger);
    }
    if description.contains("(health: starting)") {
      return ("Starting".into(), Tone::Info);
    }
  }
  let code = description
    .strip_prefix("Exited (")
    .and_then(|rest| rest.split_once(')'))
    .map(|(code, _)| code);
  match code {
    Some(code) if state == ContainerState::Exited && code != "0" => (format!("Exited ({code})"), Tone::Danger),
    _ => (state.to_string(), container_tone(state)),
  }
}

/// What to show as the state of a container.
pub(crate) fn container_status(container: &ContainerInfo) -> (SharedString, Tone) {
  let (label, tone) = describe_state(container.state, &container.status);
  (label.into(), tone)
}

/// Published ports as `host:container`, once each.
pub(crate) fn published_ports(container: &ContainerInfo) -> Vec<(u16, u16, bool)> {
  let mut ports: Vec<_> = container
    .ports
    .iter()
    .filter_map(|port| {
      Some((
        port.public_port?,
        port.private_port,
        port.protocol.eq_ignore_ascii_case("tcp"),
      ))
    })
    .collect();
  ports.sort_unstable();
  ports.dedup();
  ports
}

/// Docker writes year 1 for "never".
fn moment(at: Option<&String>) -> Option<Timestamp> {
  let at = at.and_then(|at| dockside_core::time::parse(at));
  at.filter(|at| at.as_second() > 0)
}

fn tiles(container: &ContainerInfo, extras: &ContainerExtras, cx: &App) -> Vec<(&'static str, SharedString, Tone)> {
  let mut tiles = Vec::new();
  if container.state.is_running() {
    let usage = docker_state(cx).read(cx).container_usage.get(&container.id).copied();
    let cpu = usage.and_then(|usage| usage.cpu_percent);
    let memory = usage.map(|usage| format_bytes(usage.memory));
    let network = usage.and_then(|usage| usage.network);
    let up = moment(extras.started_at.as_ref()).map(|at| format_span(at, Timestamp::now()));
    let or_dash = |text: Option<String>| SharedString::from(text.unwrap_or_else(|| "–".into()));
    tiles.extend([
      ("CPU", or_dash(cpu.map(|cpu| format!("{cpu:.1}%"))), Tone::Neutral),
      ("Memory", or_dash(memory), Tone::Neutral),
      ("Network", or_dash(network.map(format_rate)), Tone::Neutral),
      ("Up for", or_dash(up), Tone::Neutral),
    ]);
  } else if let Some(code) = extras.exit_code {
    let tone = if code == 0 { Tone::Neutral } else { Tone::Danger };
    tiles.push(("Exit code", code.to_string().into(), tone));
  }
  if let Some(count) = extras.restart_count.filter(|count| *count > 0) {
    tiles.push(("Restarts", count.to_string().into(), Tone::Warning));
  }
  tiles
}

/// How the container is, what the latest check said, and the checks that
/// failed.
fn checks(health: Option<&ContainerHealth>) -> Vec<Item> {
  let Some(health) = health else {
    return Vec::new();
  };
  let describe = |check: &HealthLogEntry| {
    let (start, end) = (moment(check.start.as_ref()), moment(check.end.as_ref()));
    let took = start
      .zip(end)
      .map(|(start, end)| end.as_millisecond() - start.as_millisecond());
    let parts = [
      start.map(dockside_core::time::format_local),
      took.map(|took| format!("took {took} ms")),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
  };
  let has_passed = |check: &HealthLogEntry| check.exit_code == Some(0);
  let (state, tone) = match health.status.as_str() {
    "healthy" => ("Healthy", Tone::Success),
    "unhealthy" => ("Unhealthy", Tone::Danger),
    _ => ("Not known yet", Tone::Info),
  };
  let mut summary = Item::of_tone(tone, state).history(
    health
      .log
      .iter()
      .map(|check| if has_passed(check) { Tone::Success } else { Tone::Danger }),
  );
  if let Some(streak) = health.failing_streak.filter(|streak| *streak > 0) {
    summary = summary.badge(format!("Failed {streak} in a row"), Tone::Danger);
  }
  if let Some(last) = health.log.last() {
    summary = summary.detail(format!("Checked {}", describe(last)));
    if has_passed(last) {
      summary = summary.more(readable_output(&last.output), false);
    }
  }
  let failures = health
    .log
    .iter()
    .rev()
    .filter(|check| !has_passed(check))
    .take(3)
    .enumerate();
  let failures = failures.map(|(ix, check)| {
    let code = check.exit_code.map(|code| format!(" with exit code {code}"));
    Item::of_tone(Tone::Danger, format!("Failed{}", code.unwrap_or_default()))
      .detail(describe(check))
      .more(readable_output(&check.output), ix == 0)
  });
  std::iter::once(summary).chain(failures).collect()
}

fn facts(container: &ContainerInfo, extras: &ContainerExtras, cx: &App) -> Vec<Fact> {
  let time = |at: Option<Timestamp>| at.map(dockside_core::time::format_local);
  let image = container.image_id.clone();
  let mut facts = vec![
    Fact::new("Image", container.image.clone()).opens(move |cx| services::open_image(&image, cx)),
    Fact::new("ID", container.short_id().to_string()),
    Fact::new("Status", container.status.clone()),
    Fact::optional("Command", container.command.clone()),
  ];
  if let Some(url) = services::container_url(cx, &container.id) {
    facts.push(Fact::new("Domain", url.clone()).opens(move |cx| cx.open_url(&url)));
  }
  let user = extras.user.clone().map(|user| Fact::new("User", user));
  let folder = extras
    .working_dir
    .clone()
    .map(|dir| Fact::new("Working directory", dir));
  facts.extend(user.into_iter().chain(folder));
  facts.extend([
    Fact::optional("Created", time(container.created)),
    Fact::optional("Started", time(moment(extras.started_at.as_ref()))),
  ]);
  if !container.state.is_running() {
    facts.push(Fact::optional("Finished", time(moment(extras.finished_at.as_ref()))));
  }
  if let Some(policy) = extras.restart_policy.as_deref() {
    let policy = match policy {
      "always" => "Always",
      "unless-stopped" => "Unless stopped by hand",
      "on-failure" => "When it fails",
      _ => "Never",
    };
    facts.push(Fact::new("Restart policy", policy));
  }
  if let Some(bytes) = extras.memory_limit {
    facts.push(Fact::new("Memory limit", format_bytes(bytes)));
  }
  if let Some(cpus) = extras.cpu_limit {
    #[allow(clippy::cast_precision_loss, reason = "nobody has that many cores")]
    let cpus = cpus as f64 / 1e9;
    facts.push(Fact::new("CPU limit", format!("{cpus} cores")));
  }
  if let Some(command) = extras.health.as_ref().and_then(|health| health.command.clone()) {
    facts.push(Fact::new("Health check", command));
  }
  if extras.is_privileged {
    facts.push(Fact::new("Privileged", "It can do anything on the machine it runs on"));
  }
  facts
}

fn project(container: &ContainerInfo) -> Vec<Item> {
  let label = |name: &str| container.labels.get(name).cloned();
  let Some(name) = label(COMPOSE_PROJECT_LABEL) else {
    return Vec::new();
  };
  let service = label("com.docker.compose.service");
  let opened = name.clone();
  let item = Item::new(AppIcon::Compose, name)
    .detail(service.map(|service| format!("Service {service}")).unwrap_or_default())
    .opens(move |cx| services::open_project(opened.clone(), cx));
  vec![item]
}

fn ports(container: &ContainerInfo) -> Vec<Item> {
  let mut ports: Vec<_> = container
    .ports
    .iter()
    .map(|port| (port.private_port, port.public_port, port.protocol.to_lowercase()))
    .collect();
  ports.sort();
  ports.dedup();
  let item = |(private, public, protocol): (u16, Option<u16>, String)| match public {
    Some(public) => {
      let item = Item::new(AppIcon::Network, format!("localhost:{public}"))
        .detail(format!("Port {private} in the container"))
        .badge(protocol.to_uppercase(), Tone::Neutral);
      if protocol == "tcp" {
        item.opens(move |cx| cx.open_url(&format!("http://localhost:{public}")))
      } else {
        item
      }
    }
    None => Item::new(AppIcon::Network, format!("Port {private}"))
      .detail("Only reachable from other containers")
      .badge(protocol.to_uppercase(), Tone::Neutral),
  };
  ports.into_iter().map(item).collect()
}

fn networks(container: &ContainerInfo, extras: &ContainerExtras) -> Vec<Item> {
  let networks = container.networks_used.iter().map(|name| {
    let details = extras.networks.iter().find(|network| network.name == *name);
    let address = details.and_then(|network| network.address.clone());
    let names = details.map(|network| {
      let names = network
        .aliases
        .iter()
        .filter(|alias| !container.id.starts_with(alias.as_str()));
      names.cloned().collect::<Vec<_>>().join(", ")
    });
    let known_as = names
      .filter(|names| !names.is_empty())
      .map(|names| format!("known as {names}"));
    let detail: Vec<String> = address.into_iter().chain(known_as).collect();
    let opened = name.clone();
    Item::new(AppIcon::Network, name.clone())
      .detail(detail.join(", "))
      .opens(move |cx| services::open_network(&opened, cx))
  });
  networks.collect()
}

fn mounts(extras: &ContainerExtras) -> Vec<Item> {
  let mounts = extras.mounts.iter().map(|mount| {
    let at = format!("At {}", mount.destination);
    let item = match (mount.kind.as_str(), &mount.name) {
      ("volume", Some(name)) => {
        let (opened, title) = (name.clone(), super::volumes::short_name(name));
        Item::new(AppIcon::Volume, title).opens(move |cx| services::open_volume(opened.clone(), cx))
      }
      ("bind", _) => {
        let item = Item::new(AppIcon::Files, mount.source.clone());
        let folder = std::path::PathBuf::from(&mount.source);
        // What is mounted may be on another machine.
        if folder.exists() {
          item.opens(move |cx| cx.reveal_path(&folder))
        } else {
          item
        }
      }
      (kind, _) => Item::new(AppIcon::Files, kind.to_string()),
    };
    let item = item.detail(at);
    if mount.rw {
      item
    } else {
      item.badge("Read-only", Tone::Neutral)
    }
  });
  mounts.collect()
}

/// Asks something about the container with this id and name.
type Prompt = fn(String, &str, &mut Window, &mut App);

impl Resource for ContainerInfo {
  const NOUN: Noun = Noun {
    one: "container",
    many: "containers",
  };
  const ICON: AppIcon = AppIcon::Container;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 200.),
    ColumnSpec::new("status", "Status", 120.),
    ColumnSpec::new("image", "Image", 190.).secondary(),
    ColumnSpec::new("ports", "Ports", 120.).secondary(),
    ColumnSpec::new("cpu", "CPU", 80.).secondary(),
    ColumnSpec::new("memory", "Memory", 95.).secondary(),
    ColumnSpec::new("project", "Project", 110.).secondary(),
    ColumnSpec::new("created", "Age", 70.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[
    DetailTab::Info,
    DetailTab::Logs,
    DetailTab::Terminal,
    DetailTab::Files,
    DetailTab::Stats,
    DetailTab::Processes,
    DetailTab::Inspect,
  ];
  const CREATE: Option<Create> = Some(Create {
    label: "Run container…",
    open: |window, cx| super::create::open_container("", window, cx),
  });

  fn id(&self) -> SharedString {
    self.id.clone().into()
  }

  fn title(&self) -> SharedString {
    self.name.clone().into()
  }

  fn cell(&self, column: &'static str, cx: &App) -> Cell {
    let usage = || docker_state(cx).read(cx).container_usage.get(&self.id).copied();
    match column {
      "name" => Cell::Name(self.name.clone().into()),
      "status" => {
        let (label, tone) = container_status(self);
        Cell::Status(label, tone)
      }
      "image" => Cell::text(self.image.clone()),
      "ports" => Cell::Links(
        published_ports(self)
          .into_iter()
          .map(|(public, private, is_tcp)| {
            let url = is_tcp.then(|| format!("http://localhost:{public}").into());
            (format!("{public}:{private}").into(), url)
          })
          .collect(),
      ),
      "cpu" => match usage().and_then(|usage| usage.cpu_percent) {
        #[allow(
          clippy::cast_possible_truncation,
          reason = "tenths of a percent are enough to sort by"
        )]
        Some(cpu) => Cell::Ranked(format!("{cpu:.1}%").into(), (cpu * 10.) as i64),
        None => Cell::Ranked(SharedString::default(), -1),
      },
      "memory" => match usage() {
        Some(usage) => Cell::Ranked(
          format_bytes(usage.memory).into(),
          i64::try_from(usage.memory).unwrap_or(i64::MAX),
        ),
        None => Cell::Ranked(SharedString::default(), -1),
      },
      "project" => Cell::optional(self.labels.get(COMPOSE_PROJECT_LABEL)),
      _ => created_cell(self.created),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some(container_status(self))
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    let extras = docker_state(cx).read(cx).container_extras.get(&self.id);
    let extras = extras.cloned().unwrap_or_default();
    vec![
      Section::Tiles("", tiles(self, &extras, cx)),
      Section::Items("Health", checks(extras.health.as_ref())),
      Section::Facts(facts(self, &extras, cx)),
      Section::Items("Part of", project(self)),
      Section::Items("Ports", ports(self)),
      Section::Items("Networks", networks(self, &extras)),
      Section::Items("Mounts", mounts(&extras)),
      Section::pairs(
        "Environment",
        extras.environment.iter().map(|(name, value)| (name, value)),
      ),
      Section::labels(&self.labels),
    ]
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    let act = |label: &'static str, icon: AppIcon, run: fn(String, &mut App)| {
      let id = self.id.clone();
      Action::new(label, icon, move |_, cx| run(id.clone(), cx))
    };
    let open = |label: &'static str, icon: Icon, tab: DetailTab| {
      let id = self.id.clone();
      Action::new(label, icon, move |_, cx| services::open_container_tab(&id, tab, cx))
    };
    let (id, name) = (self.id.clone(), self.name.clone());
    let kill = Action::new("Kill…", AppIcon::Kill, move |window, cx| {
      Destructive::KillContainer {
        id: id.clone(),
        name: name.clone(),
      }
      .request(window, cx);
    })
    .destructive();

    let mut actions = Vec::new();
    let url = services::container_url(cx, &self.id).or_else(|| {
      published_ports(self)
        .into_iter()
        .find(|(.., is_tcp)| *is_tcp)
        .map(|(public, ..)| format!("http://localhost:{public}"))
    });
    if self.state.is_running() {
      if let Some(url) = url {
        actions.push(
          Action::new("Open in browser", IconName::ExternalLink, move |_, cx| {
            cx.open_url(&url);
          })
          .prominent(),
        );
      }
      actions.extend([
        act("Stop", AppIcon::Stop, services::stop_container).prominent(),
        act("Restart", AppIcon::Restart, services::restart_container).prominent(),
        act("Pause", AppIcon::Pause, services::pause_container),
        open("Open terminal", Icon::new(AppIcon::Terminal), DetailTab::Terminal),
        open("Browse files", Icon::new(AppIcon::Files), DetailTab::Files),
      ]);
    } else if self.state.is_paused() {
      actions.extend([
        act("Resume", AppIcon::Play, services::unpause_container).prominent(),
        act("Stop", AppIcon::Stop, services::stop_container).prominent(),
      ]);
    } else {
      actions.push(act("Start", AppIcon::Play, services::start_container).prominent());
    }
    actions.push(open("View logs", Icon::new(AppIcon::Logs), DetailTab::Logs));

    let ask = |label: &'static str, icon: Icon, prompt: Prompt| {
      let (id, name) = (self.id.clone(), self.name.clone());
      Action::new(label, icon, move |window, cx| prompt(id.clone(), &name, window, cx))
    };
    let (delete_id, delete_name) = (self.id.clone(), self.name.clone());
    actions.extend([
      ask("Copy file in…", IconName::ArrowUp.into(), |id, _, window, cx| {
        container_dialogs::prompt_upload_to_container(id, window, cx);
      }),
      ask("Copy file out…", IconName::ArrowDown.into(), |id, _, window, cx| {
        container_dialogs::prompt_download_from_container(id, window, cx);
      }),
      ask("Rename…", Icon::new(AppIcon::Edit), container_dialogs::rename),
      ask("Save as image…", Icon::new(AppIcon::Image), container_dialogs::commit),
      ask(
        "Export file system…",
        IconName::ExternalLink.into(),
        container_dialogs::export,
      ),
      copy_action("Copy name", self.name.clone()),
      copy_action("Copy ID", self.id.clone()),
      pin_action(
        FavoriteRef::Container {
          id: self.id.clone(),
          name: self.name.clone(),
        },
        cx,
      ),
    ]);
    if self.state.is_running() || self.state.is_paused() {
      actions.push(kill);
    }
    actions.push(
      Action::new("Delete…", AppIcon::Trash, move |window, cx| {
        Destructive::DeleteContainer {
          id: delete_id.clone(),
          name: delete_name.clone(),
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
        for id in ids {
          services::start_container(id, cx);
        }
      }),
      BulkAction::new("Stop", AppIcon::Stop, |ids, _, cx| {
        for id in ids {
          services::stop_container(id, cx);
        }
      }),
      BulkAction::new("Restart", AppIcon::Restart, |ids, _, cx| {
        for id in ids {
          services::restart_container(id, cx);
        }
      }),
      BulkAction::new("Delete…", AppIcon::Trash, |ids, window, cx| {
        let delete = |container: &Self| {
          Some(Destructive::DeleteContainer {
            id: container.id.clone(),
            name: container.name.clone(),
          })
        };
        let consequence = "Files written inside them are lost. Named volumes are kept.";
        delete_ticked(&ids, consequence, delete, window, cx);
      })
      .destructive(),
    ]
  }

  fn collection_note(cx: &App) -> Option<String> {
    let running = Self::all(cx).iter().filter(|c| c.state.is_running()).count();
    let hidden = docker_state(cx).read(cx).containers.len() - Self::all(cx).len();
    Some(if hidden == 0 {
      format!("{running} running")
    } else {
      format!("{running} running, {hidden} of Kubernetes hidden")
    })
  }

  fn collection_actions() -> Vec<Action> {
    vec![Action::new(
      "Show or hide Kubernetes containers",
      AppIcon::Kubernetes,
      |_, cx| {
        services::toggle_kubernetes_containers(cx);
      },
    )]
  }

  fn opened(&self, cx: &mut App) {
    services::inspect_container_extras(self.id.clone(), cx);
  }

  fn poll(cx: &mut App) {
    services::refresh_container_usage(cx);
    if let Some(id) = Self::selected_id(cx) {
      services::inspect_container_extras(id.to_string(), cx);
    }
  }

  fn poll_interval(_: &App) -> Duration {
    Duration::from_secs(5)
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    let id = self.id.clone();
    let is_current = |id: String| {
      move |cx: &App| {
        docker_state(cx)
          .read(cx)
          .containers
          .iter()
          .any(|container| container.id == id && container.state.is_running())
      }
    };
    match tab {
      DetailTab::Logs => {
        let start = Rc::new(move |request: LogRequest, stream, cx: &mut App| {
          services::follow_container_logs(&id, request.timestamps, stream, cx)
        });
        Some(LogsPane::open(Vec::new(), false, start, cx))
      }
      DetailTab::Terminal => {
        let is_running = is_current(id.clone());
        let start: StartShell = Rc::new(move |_, cx| {
          if !is_running(cx) {
            return Err("Start the container to open a terminal in it.".into());
          }
          let host = services::docker_host().ok_or("Docker isn't connected.")?;
          Ok(TerminalSessionType::docker_exec(
            host,
            id.clone(),
            services::preferred_shell(cx),
          ))
        });
        Some(ShellPane::open(Vec::new(), start, cx))
      }
      DetailTab::Files => {
        let ssh_port = self
          .ports
          .iter()
          .find(|port| port.private_port == 22)
          .and_then(|port| port.public_port);
        let source = ContainerFiles {
          id,
          name: self.name.clone(),
          ssh_port,
        };
        Some(FilesPane::open(source, window, cx))
      }
      DetailTab::Stats => Some(StatsPane::open(id, cx)),
      DetailTab::Processes => Some(Pane::new(cx.new(|cx| ProcessView::for_container(id, window, cx)))),
      DetailTab::Inspect => Some(TextPane::open(
        "json",
        move |cx| {
          let id = id.clone();
          services::ask_docker(cx, move |docker| async move { docker.inspect_container(&id).await })
        },
        window,
        cx,
      )),
      _ => None,
    }
  }

  fn all(cx: &App) -> Vec<Self> {
    let state = docker_state(cx).read(cx);
    let shows_all = settings_state(cx).read(cx).settings.show_kubernetes_containers;
    // One that something else opened is shown whatever it is.
    let is_open = |id: &str| matches!(&state.selection, Selection::Container(open) if open.id == id);
    let containers = state.containers.iter();
    containers
      .filter(|container| shows_all || !container.is_kubernetes() || is_open(&container.id))
      .cloned()
      .collect()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).containers_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_containers(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Container(container) => Some(container.id.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |container| Selection::Container(container.clone()));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::ContainersUpdated
        | StateChanged::ContainerDetailsUpdated
        | StateChanged::SelectionChanged
        | StateChanged::ViewChanged
    )
  }
}

struct ContainerFiles {
  id: String,
  name: String,
  ssh_port: Option<u16>,
}

impl FileSource for ContainerFiles {
  fn list(&self, path: String, cx: &mut App) -> Task<anyhow::Result<Vec<FileEntry>>> {
    let id = self.id.clone();
    services::ask_docker(cx, move |docker| async move {
      docker.list_container_files(&id, &path).await
    })
  }

  fn read(&self, path: String, cx: &mut App) -> Task<anyhow::Result<String>> {
    let id = self.id.clone();
    services::ask_docker(
      cx,
      move |docker| async move { docker.read_container_file(&id, &path).await },
    )
  }

  fn resolve(&self, path: String, cx: &mut App) -> Task<anyhow::Result<(String, bool)>> {
    let id = self.id.clone();
    services::ask_docker(cx, move |docker| async move {
      let target = docker.resolve_symlink(&id, &path).await?;
      let is_dir = docker.is_directory(&id, &target).await?;
      Ok((target, is_dir))
    })
  }

  fn can_open_in_editor(&self) -> bool {
    true
  }

  fn open_in_editor(&self, path: &str, is_dir: bool, cx: &mut App) {
    services::open_container_in_editor(&self.name, path, is_dir, self.ssh_port, cx);
  }
}

struct StatsPane {
  container_id: String,
  sampler: StatsSampler,
  latest: Option<(ContainerStats, Option<StatsRate>)>,
  cpu: History,
  memory: History,
  network: History,
  disk: History,
  _poll: Task<()>,
  _state: Subscription,
}

impl StatsPane {
  fn open(container_id: String, cx: &mut App) -> Pane {
    let interval = settings_state(cx).read(cx).settings.stats_refresh_interval.max(1);
    Pane::new(cx.new(|cx: &mut Context<'_, Self>| Self {
      container_id,
      sampler: StatsSampler::default(),
      latest: None,
      cpu: History::default(),
      memory: History::out_of(100.),
      network: History::default(),
      disk: History::default(),
      _poll: cx.spawn(async move |this, cx| {
        loop {
          let Ok(sample) = this.update(cx, |this, cx| {
            let id = this.container_id.clone();
            services::ask_docker(cx, move |docker| async move { docker.get_container_stats(&id).await })
          }) else {
            break;
          };
          let sample = sample.await;
          if this.update(cx, |this, cx| this.record(sample.ok(), cx)).is_err() {
            break;
          }
          cx.background_executor().timer(Duration::from_secs(interval)).await;
        }
      }),
      _state: cx.subscribe(&docker_state(cx), |_, _, event, cx| {
        if matches!(event, StateChanged::ContainersUpdated) {
          cx.notify();
        }
      }),
    }))
  }

  fn record(&mut self, stats: Option<ContainerStats>, cx: &mut Context<'_, Self>) {
    let Some(stats) = stats else {
      return;
    };
    let rate = self.sampler.sample(&stats);
    self.memory.push(stats.memory_percent);
    if let Some(rate) = rate {
      self.cpu.push(rate.cpu_percent);
      self.network.push(rate.network_bytes_per_sec);
      self.disk.push(rate.disk_bytes_per_sec);
    }
    self.latest = Some((stats, rate));
    cx.notify();
  }
}

impl Render for StatsPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let is_running = docker_state(cx)
      .read(cx)
      .containers
      .iter()
      .any(|container| container.id == self.container_id && container.state.is_running());
    if !is_running {
      return message(
        Icon::new(AppIcon::Activity),
        "Not running",
        "A container only uses resources while it runs.",
        cx,
      );
    }
    let Some((stats, rate)) = &self.latest else {
      return render_loading("stats", cx);
    };
    let theme = cx.theme();
    // The first sample has nothing to be compared with.
    let rate_or_wait = |value: Option<String>| value.unwrap_or_else(|| "Measuring…".to_string());
    div().size_full().child(pane_scroll(
      "stats",
      stat_cards()
        .child(stat_card(
          "CPU",
          rate_or_wait(rate.map(|rate| format!("{:.1}%", rate.cpu_percent))),
          format!("{} cores available", stats.online_cpus),
          &self.cpu,
          theme.primary,
          cx,
        ))
        .child(stat_card(
          "Memory",
          format_bytes(stats.memory_usage),
          format!("{:.1}% of {}", stats.memory_percent, format_bytes(stats.memory_limit)),
          &self.memory,
          theme.primary,
          cx,
        ))
        .child(stat_card(
          "Network",
          rate_or_wait(rate.map(|rate| format_rate(rate.network_bytes_per_sec))),
          format!(
            "{} in, {} out",
            format_bytes(stats.network_rx),
            format_bytes(stats.network_tx)
          ),
          &self.network,
          theme.primary,
          cx,
        ))
        .child(stat_card(
          "Disk",
          rate_or_wait(rate.map(|rate| format_rate(rate.disk_bytes_per_sec))),
          format!(
            "{} read, {} written",
            format_bytes(stats.block_read),
            format_bytes(stats.block_write)
          ),
          &self.disk,
          theme.primary,
          cx,
        )),
    ))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_state_that_needs_attention_says_why() {
    let describe = |state, text| describe_state(state, text).0;
    assert_eq!(describe(ContainerState::Running, "Up 5 minutes"), "Running");
    assert_eq!(
      describe(ContainerState::Running, "Up 5 minutes (unhealthy)"),
      "Unhealthy"
    );
    assert_eq!(
      describe(ContainerState::Running, "Up 2 seconds (health: starting)"),
      "Starting"
    );
    assert_eq!(describe(ContainerState::Exited, "Exited (0) 3 hours ago"), "Exited");
    assert_eq!(
      describe_state(ContainerState::Exited, "Exited (137) 3 hours ago"),
      ("Exited (137)".to_string(), Tone::Danger)
    );
  }
}
