//! The icon in the menu bar: what runs, and the commands for it.
//!
//! There is none on Linux, where gpui ends the app with its last window.

use std::collections::HashMap;
use std::sync::Arc;

use dockside_core::platform::Platform;
use gpui_kit::{App, AppContext, Context, Entity, Global, Subscription, Task};
use muda::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use rust_embed::RustEmbed;
use tray_icon::{TrayIcon, TrayIconBuilder};

use crate::services;
use crate::state::{CurrentView, DetailTab, StateChanged, docker_state};

/// More would run off the screen. The window has the rest.
const MOST_CONTAINERS: usize = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
  Open,
  Show(CurrentView),
  StartMachine(String),
  StopMachine(String),
  RestartMachine(String),
  OpenContainer(String, DetailTab),
  StopContainer(String),
  RestartContainer(String),
  Quit,
}

impl Command {
  fn run(self, cx: &mut App) {
    match self {
      Self::Open => crate::show_window(cx),
      Self::Show(view) => {
        crate::show_window(cx);
        services::set_view(view, cx);
      }
      Self::StartMachine(name) => services::start_machine(&name, cx),
      Self::StopMachine(name) => services::stop_machine(&name, cx),
      Self::RestartMachine(name) => services::restart_machine(&name, cx),
      Self::OpenContainer(id, tab) => {
        crate::show_window(cx);
        services::open_container_tab(&id, tab, cx);
      }
      Self::StopContainer(id) => services::stop_container(id, cx),
      Self::RestartContainer(id) => services::restart_container(id, cx),
      Self::Quit => {
        services::stop_watchers(cx);
        cx.quit();
      }
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
  Command(String, Command),
  Group(String, Vec<Entry>),
  /// Says something and does nothing.
  Note(String),
  Line,
}

fn command(label: &str, command: Command) -> Entry {
  Entry::Command(label.to_string(), command)
}

struct Running {
  id: String,
  name: String,
}

/// `machines` are names with whether they run. `None` where there are none to
/// manage.
fn entries(machines: Option<&[(String, bool)]>, running: &[Running]) -> Vec<Entry> {
  let mut entries = vec![command("Open Dockside", Command::Open), Entry::Line];
  if let Some(machines) = machines {
    for (name, is_running) in machines {
      let commands = if *is_running {
        vec![
          command("Stop", Command::StopMachine(name.clone())),
          command("Restart", Command::RestartMachine(name.clone())),
        ]
      } else {
        vec![command("Start", Command::StartMachine(name.clone()))]
      };
      let status = if *is_running { "running" } else { "stopped" };
      entries.push(Entry::Group(format!("{name} ({status})"), commands));
    }
    if machines.is_empty() {
      entries.push(command("Create a machine…", Command::Show(CurrentView::Machines)));
    }
    entries.push(Entry::Line);
  }
  if running.is_empty() {
    entries.push(Entry::Note("No running containers".into()));
  }
  for container in running.iter().take(MOST_CONTAINERS) {
    let id = || container.id.clone();
    entries.push(Entry::Group(
      container.name.clone(),
      vec![
        command("Show", Command::OpenContainer(id(), DetailTab::Info)),
        command("Logs", Command::OpenContainer(id(), DetailTab::Logs)),
        command("Terminal", Command::OpenContainer(id(), DetailTab::Terminal)),
        Entry::Line,
        command("Restart", Command::RestartContainer(id())),
        command("Stop", Command::StopContainer(id())),
      ],
    ));
  }
  if running.len() > MOST_CONTAINERS {
    let rest = format!("{} more…", running.len() - MOST_CONTAINERS);
    entries.push(Entry::Command(rest, Command::Show(CurrentView::Containers)));
  }
  entries.extend([Entry::Line, command("Quit Dockside", Command::Quit)]);
  entries
}

fn current_entries(cx: &App) -> Vec<Entry> {
  let state = docker_state(cx).read(cx);
  let machines: Vec<(String, bool)> = state
    .colima_vms()
    .map(|machine| (machine.name.clone(), machine.status.is_running()))
    .collect();
  let mut running: Vec<Running> = state
    .containers
    .iter()
    .filter(|container| container.state.is_running() && !container.is_kubernetes())
    .map(|container| Running {
      id: container.id.clone(),
      name: container.name.clone(),
    })
    .collect();
  running.sort_by(|a, b| a.name.cmp(&b.name));
  let has_machines = Platform::detect().supports_colima();
  entries(has_machines.then_some(machines.as_slice()), &running)
}

/// Adds `entries` through `append`, and notes what each command's id stands
/// for.
fn build(
  entries: &[Entry],
  append: &dyn Fn(&dyn muda::IsMenuItem) -> muda::Result<()>,
  commands: &mut HashMap<MenuId, Command>,
) -> muda::Result<()> {
  for entry in entries {
    match entry {
      Entry::Command(label, command) => {
        let item = MenuItem::new(label, true, None);
        commands.insert(item.id().clone(), command.clone());
        append(&item)?;
      }
      Entry::Group(label, entries) => {
        let group = Submenu::new(label, true);
        build(entries, &|item| group.append(item), commands)?;
        append(&group)?;
      }
      Entry::Note(text) => append(&MenuItem::new(text, false, None))?,
      Entry::Line => append(&PredefinedMenuItem::separator())?,
    }
  }
  Ok(())
}

#[derive(RustEmbed)]
#[folder = "assets"]
#[include = "icon.png"]
struct TrayAssets;

fn load_icon() -> anyhow::Result<tray_icon::Icon> {
  let data = TrayAssets::get("icon.png").ok_or_else(|| anyhow::anyhow!("icon.png isn't embedded"))?;
  // The menu bar of macOS has room for 22 points, drawn at twice that.
  let size = if cfg!(target_os = "macos") { 44 } else { 32 };
  let image = image::load_from_memory(&data.data)?.into_rgba8();
  let image = image::imageops::resize(&image, size, size, image::imageops::FilterType::Lanczos3);
  Ok(tray_icon::Icon::from_rgba(image.into_raw(), size, size)?)
}

struct Tray {
  icon: TrayIcon,
  entries: Vec<Entry>,
  commands: HashMap<MenuId, Command>,
  _changes: Subscription,
  _clicks: Task<()>,
}

struct TheTray(#[allow(dead_code, reason = "keeps the icon in the menu bar")] Entity<Tray>);

impl Global for TheTray {}

impl Tray {
  fn new(icon: TrayIcon, cx: &mut Context<'_, Self>) -> Self {
    let (clicked, clicks) = smol::channel::unbounded();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
      clicked.try_send(event.id).ok();
    })));
    let mut tray = Self {
      icon,
      entries: Vec::new(),
      commands: HashMap::new(),
      _changes: cx.subscribe(&docker_state(cx), |this, _, event: &StateChanged, cx| {
        if matches!(event, StateChanged::MachinesUpdated | StateChanged::ContainersUpdated) {
          this.update(cx);
        }
      }),
      _clicks: cx.spawn(async move |this, cx| {
        while let Ok(id) = clicks.recv().await {
          let command = this.read_with(cx, |this, _| this.commands.get(&id).cloned());
          let Ok(command) = command else { break };
          if let Some(command) = command {
            cx.update(|cx| command.run(cx));
          }
        }
      }),
    };
    tray.update(cx);
    tray
  }

  fn update(&mut self, cx: &App) {
    let entries = current_entries(cx);
    // An open menu closes when it is replaced.
    if entries == self.entries {
      return;
    }
    let menu = Menu::new();
    let mut commands = HashMap::new();
    match build(&entries, &|item| menu.append(item), &mut commands) {
      Ok(()) => {
        self.icon.set_menu(Some(Box::new(menu)));
        self.entries = entries;
        self.commands = commands;
      }
      Err(err) => tracing::warn!("Couldn't update the tray menu: {err}"),
    }
  }
}

/// Put the icon in the menu bar. The app works without it.
pub fn show(cx: &mut App) {
  let icon = load_icon().and_then(|icon| {
    let tray = TrayIconBuilder::new()
      // The system remembers by this whether the icon is hidden.
      .with_id("dev.dockside.app")
      .with_tooltip("Dockside")
      .with_icon(icon)
      .with_menu_on_left_click(true)
      .build()?;
    Ok(tray)
  });
  match icon {
    Ok(icon) => {
      let tray = cx.new(|cx| Tray::new(icon, cx));
      cx.set_global(TheTray(tray));
    }
    Err(err) => tracing::warn!("Couldn't add the tray icon: {err:#}"),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn running(count: usize) -> Vec<Running> {
    let one = |ix: usize| Running {
      id: ix.to_string(),
      name: format!("web-{ix}"),
    };
    (0..count).map(one).collect()
  }

  #[test]
  fn machines_offer_what_their_state_allows() {
    let machines = [("work".to_string(), true), ("spare".to_string(), false)];
    let entries = entries(Some(&machines), &[]);
    let expected = [
      Entry::Group(
        "work (running)".into(),
        vec![
          command("Stop", Command::StopMachine("work".into())),
          command("Restart", Command::RestartMachine("work".into())),
        ],
      ),
      Entry::Group(
        "spare (stopped)".into(),
        vec![command("Start", Command::StartMachine("spare".into()))],
      ),
    ];
    assert_eq!(entries[2..4], expected);
  }

  #[test]
  fn long_lists_end_in_the_window() {
    let entries = entries(None, &running(MOST_CONTAINERS + 3));
    let groups = entries.iter().filter(|entry| matches!(entry, Entry::Group(..)));
    assert_eq!(groups.count(), MOST_CONTAINERS);
    assert!(entries.contains(&command("3 more…", Command::Show(CurrentView::Containers))));
  }
}
