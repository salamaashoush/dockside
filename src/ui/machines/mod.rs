//! Machines that run containers: Colima's virtual machines, and this computer
//! itself where Docker runs on it directly.

mod host_dialog;
mod machine_dialog;
mod stats;

use std::rc::Rc;

use dockside_core::colima::{
  ColimaClient, ColimaConfig, ColimaVm, Machine, MachineId, MountConfig, VmRuntime, VmStatus,
};
use dockside_core::docker::DockerHostInfo;
use dockside_core::files::FileEntry;
use gpui_kit::component::{Icon, IconName, WindowExt};
use gpui_kit::{App, ClipboardItem, SharedString, Task, Window, prelude::*};

use self::host_dialog::HostDialog;
use self::machine_dialog::MachineDialog;
use self::stats::StatsPane;
use crate::assets::AppIcon;
use crate::services;
use crate::state::{CurrentView, DetailTab, LoadState, Selection, StateChanged, docker_state, settings_state};
use crate::terminal::TerminalSessionType;
use crate::ui::components::{ProcessView, Tone};
use crate::ui::destructive::Destructive;
use crate::ui::resource::{
  Action, Cell, ColumnSpec, Create, Fact, FileSource, FilesPane, LogRequest, LogsPane, Noun, Pane, Resource, Section,
  ShellPane, StartShell, YamlPane, YamlSource,
};
use crate::ui::shell::DialogShell;

fn gigabytes(bytes: u64) -> Cell {
  #[allow(clippy::cast_precision_loss, reason = "rounded for display")]
  let size = bytes as f64 / f64::from(1 << 30);
  Cell::Ranked(
    format!("{} GiB", (size * 10.).round() / 10.).into(),
    i64::try_from(bytes).unwrap_or(i64::MAX),
  )
}

fn runs(machine: &Machine) -> String {
  let Some(vm) = machine.as_colima() else {
    return "Docker".to_string();
  };
  let engine = match vm.runtime {
    VmRuntime::Docker => "Docker",
    VmRuntime::Containerd => "containerd",
    VmRuntime::Incus => "Incus",
    VmRuntime::None => "Nothing",
  };
  if vm.kubernetes {
    format!("{engine}, Kubernetes")
  } else {
    engine.to_string()
  }
}

fn describe_status(machine: &Machine, cx: &App) -> (SharedString, Tone) {
  if let Some(busy) = docker_state(cx).read(cx).busy_machines.get(machine.name()) {
    return (
      format!("{busy}…").trim_end_matches(" on…").to_string().into(),
      Tone::Info,
    );
  }
  match machine {
    Machine::Host(_) => ("Running".into(), Tone::Success),
    Machine::Colima(vm) => match vm.status {
      VmStatus::Running => ("Running".into(), Tone::Success),
      VmStatus::Stopped => ("Stopped".into(), Tone::Neutral),
      VmStatus::Unknown => ("Broken".into(), Tone::Danger),
    },
  }
}

pub fn open_create_dialog(window: &mut Window, cx: &mut App) {
  let form = cx.new(|cx| MachineDialog::new_create(window, cx));
  open_dialog("New machine".into(), "Create", form, window, cx, |name, config, cx| {
    services::create_machine(&name, config, cx);
  });
}

fn open_edit_dialog(vm: &ColimaVm, window: &mut Window, cx: &mut App) {
  let config = match ColimaClient::read_config(&vm.name) {
    Ok(config) => config,
    Err(err) => {
      services::report_failure(format!("Can't edit {}: {err:#}", vm.name), cx);
      return;
    }
  };
  let form = cx.new(|cx| MachineDialog::new_edit(vm.name.clone(), config, window, cx));
  let save = if vm.status.is_running() {
    "Save and restart"
  } else {
    "Save"
  };
  let title = format!("Edit {}", vm.name).into();
  open_dialog(title, save, form, window, cx, |name, config, cx| {
    services::edit_machine(&name, config, cx);
  });
}

fn open_dialog(
  title: SharedString,
  submit: &'static str,
  form: gpui_kit::Entity<MachineDialog>,
  window: &mut Window,
  cx: &mut App,
  run: fn(String, ColimaConfig, &mut App),
) {
  let filled_in = form.clone();
  DialogShell::new(title)
    .width(760.)
    .confirm(submit, move |window, cx| {
      let form = filled_in.read(cx);
      let (name, config) = (form.name(cx), form.config(cx));
      if !name.is_empty() {
        window.close_dialog(cx);
        run(name, config, cx);
      }
    })
    .show(form, window, cx);
}

fn configure_host(host: &DockerHostInfo, window: &mut Window, cx: &mut App) {
  let form = cx.new(|cx| HostDialog::new(host.clone(), window, cx));
  DialogShell::new("Docker engine settings")
    .width(650.)
    .show(form, window, cx);
}

fn host_sections(host: &DockerHostInfo) -> Vec<Section> {
  let count = |label, n: u64, tone| (label, i64::try_from(n).unwrap_or(i64::MAX), tone);
  vec![
    Section::Counts(
      "Containers",
      vec![
        count("Running", host.containers_running, Tone::Success),
        count("Paused", host.containers_paused, Tone::Neutral),
        count("Stopped", host.containers_stopped, Tone::Neutral),
      ],
    ),
    Section::Facts(vec![
      Fact::new("Docker", format!("{} (API {})", host.docker_version, host.api_version)),
      Fact::optional("System", Some(host.os.clone())),
      Fact::optional("Kernel", Some(host.kernel.clone())),
      Fact::optional("Architecture", Some(host.arch.clone())),
      Fact::optional("Runtime", Some(host.runtime.clone())),
      Fact::optional("Storage driver", Some(host.storage_driver.clone())),
      Fact::optional("Data", Some(host.docker_root.clone())),
      Fact::optional("Socket", Some(host.docker_socket.clone())),
    ]),
  ]
}

fn vm_sections(vm: &ColimaVm, cx: &App) -> Vec<Section> {
  let details = docker_state(cx).read(cx).machine_details.get(&vm.name);
  let os = details.and_then(|details| details.os.as_ref());
  let config = details.and_then(|details| details.config.as_ref().ok());
  let mut facts = vec![
    Fact::optional("System", os.map(|os| os.pretty_name.clone())),
    Fact::optional("Kernel", os.map(|os| os.kernel.clone())),
    Fact::new("Architecture", vm.arch.to_string()),
    Fact::optional(
      "Virtualization",
      vm.driver
        .clone()
        .or_else(|| config.map(|config| config.vm_type.display_name().to_string())),
    ),
    Fact::optional(
      "File sharing",
      vm.mount_type
        .or_else(|| config.map(|config| config.mount_type))
        .map(|kind| kind.to_string()),
    ),
    Fact::optional("Address", vm.address.clone()),
    Fact::optional("Docker socket", vm.docker_socket.clone()),
  ];
  if let Some(Err(problem)) = details.map(|details| details.config.as_ref()) {
    facts.push(Fact::new("Settings", format!("Can't be read: {problem}")));
  }
  let mut sections = vec![Section::Facts(facts)];
  let Some(config) = config else {
    return sections;
  };
  if vm.kubernetes {
    let kubernetes = &config.kubernetes;
    sections.push(Section::List(
      "Kubernetes",
      std::iter::once(kubernetes.version.clone())
        .chain(kubernetes.k3s_args.iter().cloned())
        .filter(|line| !line.is_empty())
        .map(SharedString::from)
        .collect(),
    ));
  }
  let mount = |mount: &MountConfig| {
    let access = if mount.writable { "writable" } else { "read-only" };
    SharedString::from(format!("{} ({access})", mount.location))
  };
  let mounts = if config.mounts.is_empty() {
    vec!["Your home folder (writable)".into()]
  } else {
    config.mounts.iter().map(mount).collect()
  };
  sections.extend([
    Section::List("Shared folders", mounts),
    Section::pairs("Environment", &config.env),
    Section::List(
      "DNS servers",
      config.network.dns.iter().cloned().map(SharedString::from).collect(),
    ),
    Section::pairs("DNS names", &config.network.dns_hosts),
    Section::List(
      "Provision scripts",
      config
        .provision
        .iter()
        .map(|script| format!("{}: {}", script.mode, summary(&script.script)).into())
        .collect(),
    ),
  ]);
  sections
}

/// The first line of a script that does something.
fn summary(script: &str) -> &str {
  script
    .lines()
    .map(str::trim)
    .find(|line| !line.is_empty() && !line.starts_with('#'))
    .unwrap_or("empty")
}

fn host_actions(host: &DockerHostInfo) -> Vec<Action> {
  let host = host.clone();
  vec![
    Action::new("Settings…", AppIcon::Edit, move |window, cx| {
      configure_host(&host, window, cx);
    })
    .prominent(),
    Action::new("Restart Docker", AppIcon::Restart, |_, cx| {
      services::restart_docker_daemon(cx);
    }),
    Action::new("Clean up…", AppIcon::Trash, |_, cx| {
      services::set_view(CurrentView::CleanUp, cx);
    }),
  ]
}

fn vm_actions(vm: &ColimaVm, cx: &App) -> Vec<Action> {
  let act = |label: &'static str, icon: Icon, run: fn(&str, &mut App)| {
    let name = vm.name.clone();
    Action::new(label, icon, move |_, cx| run(&name, cx))
  };
  let ask = |label: &'static str, icon: AppIcon, prompt: Destructive| {
    Action::new(label, icon, move |window, cx| prompt.clone().request(window, cx))
  };
  let state = docker_state(cx).read(cx);
  let is_busy = state.busy_machines.contains_key(&vm.name);
  let has_kubernetes = vm.kubernetes;
  let mut actions = Vec::new();
  if vm.status.is_running() && !is_busy {
    if services::active_machine(cx) != Some(MachineId::Colima(vm.name.clone())) && vm.runtime == VmRuntime::Docker {
      actions.push(
        act("Switch to it", IconName::Check.into(), |name, cx| {
          services::switch_runtime(&MachineId::Colima(name.to_string()), cx);
        })
        .prominent(),
      );
    }
    actions.extend([
      act("Stop", AppIcon::Stop.into(), services::stop_machine).prominent(),
      act("Restart", AppIcon::Restart.into(), services::restart_machine).prominent(),
      act("Open terminal", AppIcon::Terminal.into(), |name, cx| {
        services::open_machine_tab(name, DetailTab::Terminal, cx);
      }),
      act("Browse files", AppIcon::Files.into(), |name, cx| {
        services::open_machine_tab(name, DetailTab::Files, cx);
      }),
    ]);
    if vm.runtime == VmRuntime::Docker {
      let name = vm.name.clone();
      let label = if has_kubernetes {
        "Use in docker and kubectl too"
      } else {
        "Use in docker too"
      };
      actions.push(Action::new(label, IconName::SquareTerminal, move |_, cx| {
        services::set_default_machine(&name, has_kubernetes, cx);
      }));
    }
    actions.push(act(
      "Update engine",
      AppIcon::Refresh.into(),
      services::update_machine_runtime,
    ));
    let scripts = state
      .machine_details
      .get(&vm.name)
      .and_then(|details| details.config.as_ref().ok())
      .map(|config| config.provision.clone())
      .unwrap_or_default();
    for script in scripts {
      let name = vm.name.clone();
      let label = format!("Run “{}”", summary(&script.script).chars().take(30).collect::<String>());
      actions.push(Action::new(label, AppIcon::Play, move |_, cx| {
        services::run_provision_script(&name, script.clone(), cx);
      }));
    }
    if has_kubernetes {
      actions.extend([
        act(
          "Start Kubernetes",
          AppIcon::Kubernetes.into(),
          services::start_kubernetes,
        ),
        act("Stop Kubernetes", AppIcon::Kubernetes.into(), services::stop_kubernetes),
      ]);
    } else {
      let machine = vm.name.clone();
      actions.push(ask(
        "Enable Kubernetes…",
        AppIcon::Kubernetes,
        Destructive::RestartForKubernetes { machine },
      ));
    }
  } else if !is_busy {
    actions.push(act("Start", AppIcon::Play.into(), services::start_machine).prominent());
  }
  if is_busy {
    return actions;
  }
  let edited = vm.clone();
  actions.extend([
    Action::new("Edit…", AppIcon::Edit, move |window, cx| {
      open_edit_dialog(&edited, window, cx);
    }),
    act("Copy SSH settings", AppIcon::Copy.into(), |name, cx| {
      let name = name.to_string();
      let settings = services::ask_colima(cx, move || ColimaClient::ssh_config(&name));
      cx.spawn(async move |cx| {
        let settings = settings.await;
        cx.update(|cx| match settings {
          Ok(settings) => cx.write_to_clipboard(ClipboardItem::new_string(settings)),
          Err(err) => services::report_failure(format!("Couldn't get the SSH settings: {err:#}"), cx),
        });
      })
      .detach();
    }),
  ]);
  if vm.status.is_running() && has_kubernetes {
    let machine = vm.name.clone();
    actions.push(
      ask(
        "Reset Kubernetes…",
        AppIcon::Kubernetes,
        Destructive::ResetKubernetes { machine },
      )
      .destructive(),
    );
  }
  let (name, with_data) = (vm.name.clone(), vm.name.clone());
  actions.extend([
    ask("Delete…", AppIcon::Trash, Destructive::DeleteMachine { name }).destructive(),
    ask(
      "Delete with its data…",
      AppIcon::Trash,
      Destructive::DeleteMachineData { name: with_data },
    )
    .destructive(),
  ]);
  actions
}

impl Resource for Machine {
  const NOUN: Noun = Noun {
    one: "machine",
    many: "machines",
  };
  const ICON: AppIcon = AppIcon::Machine;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 190.),
    ColumnSpec::new("status", "Status", 170.),
    ColumnSpec::new("used", "Used by", 120.).secondary(),
    ColumnSpec::new("runs", "Runs", 170.).secondary(),
    ColumnSpec::new("cpus", "CPUs", 80.).secondary(),
    ColumnSpec::new("memory", "Memory", 100.).secondary(),
    ColumnSpec::new("disk", "Disk", 100.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[
    DetailTab::Info,
    DetailTab::Stats,
    DetailTab::Logs,
    DetailTab::Terminal,
    DetailTab::Files,
    DetailTab::Processes,
    DetailTab::Yaml,
  ];
  const CREATE: Option<Create> = Some(Create {
    label: "New machine…",
    open: open_create_dialog,
  });

  fn id(&self) -> SharedString {
    match self {
      // A machine can't have this name, so the two never clash.
      Self::Host(_) => "host/".into(),
      Self::Colima(vm) => vm.name.clone().into(),
    }
  }

  fn tabs(&self) -> &'static [DetailTab] {
    match self {
      Self::Host(_) => &[DetailTab::Info, DetailTab::Stats, DetailTab::Processes],
      Self::Colima(_) => Self::TABS,
    }
  }

  fn title(&self) -> SharedString {
    self.name().to_string().into()
  }

  fn cell(&self, column: &'static str, cx: &App) -> Cell {
    match column {
      "name" => Cell::Name(self.title()),
      "status" => {
        let (label, tone) = describe_status(self, cx);
        Cell::Status(label, tone)
      }
      "used" if services::active_machine(cx) == Some(Machine::id(self)) => {
        Cell::Status("Dockside".into(), Tone::Success)
      }
      "used" => Cell::text(""),
      "runs" => Cell::text(runs(self)),
      "cpus" => Cell::Ranked(self.cpus().to_string().into(), self.cpus().into()),
      "memory" => gigabytes(self.memory()),
      _ => self.as_colima().map_or_else(|| Cell::text(""), |vm| gigabytes(vm.disk)),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    None
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    let label = |cell: Cell| cell.label();
    let (status, _) = describe_status(self, cx);
    let mut facts = vec![
      Fact::new("Status", status),
      Fact::new("Runs", runs(self)),
      Fact::new("CPUs", self.cpus().to_string()),
      Fact::new("Memory", label(gigabytes(self.memory()))),
    ];
    match self {
      Self::Host(host) => {
        let mut sections = vec![Section::Facts(facts)];
        sections.extend(host_sections(host));
        sections
      }
      Self::Colima(vm) => {
        facts.push(Fact::new("Disk", label(gigabytes(vm.disk))));
        let mut sections = vec![Section::Facts(facts)];
        sections.extend(vm_sections(vm, cx));
        sections
      }
    }
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    match self {
      Self::Host(host) => {
        let mut actions = host_actions(host);
        if services::active_machine(cx) != Some(MachineId::Host) {
          actions.insert(
            0,
            Action::new("Switch to it", IconName::Check, |_, cx| {
              services::switch_runtime(&MachineId::Host, cx);
            })
            .prominent(),
          );
        }
        actions
      }
      Self::Colima(vm) => vm_actions(vm, cx),
    }
  }

  fn collection_actions() -> Vec<Action> {
    vec![
      Action::new("Update every engine", AppIcon::Refresh, |_, cx| {
        services::update_all_machines(cx);
      }),
      Action::new("Delete unused downloads", AppIcon::Trash, |_, cx| {
        services::prune_cache(cx);
      }),
    ]
  }

  fn collection_note(cx: &App) -> Option<String> {
    if !settings_state(cx).read(cx).settings.colima_enabled {
      return Some("Colima is turned off in Settings".to_string());
    }
    let machines = &docker_state(cx).read(cx).machines;
    let running = machines.iter().filter(|machine| machine.is_running()).count();
    Some(format!("{running} running"))
  }

  fn opened(&self, cx: &mut App) {
    if let Self::Colima(vm) = self {
      services::load_machine_details(&vm.name, cx);
    }
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    let vm = match (tab, self) {
      (DetailTab::Stats, _) => return Some(StatsPane::open(Machine::id(self), cx)),
      (DetailTab::Processes, _) => {
        return Some(Pane::new(cx.new(|cx| ProcessView::for_machine(self, window, cx))));
      }
      (_, Self::Colima(vm)) => vm,
      (_, Self::Host(_)) => return None,
    };
    let name = vm.name.clone();
    match tab {
      DetailTab::Logs => {
        let mut services = match vm.runtime {
          VmRuntime::Docker => vec!["Docker", "containerd"],
          VmRuntime::Containerd => vec!["containerd"],
          VmRuntime::Incus | VmRuntime::None => Vec::new(),
        };
        if vm.kubernetes {
          services.push("Kubernetes");
        }
        services.push("System");
        let start = Rc::new(move |request: LogRequest, stream, cx: &mut App| {
          let unit = match request.source.as_deref() {
            Some("Docker") => Some("docker"),
            Some("containerd") => Some("containerd"),
            Some("Kubernetes") => Some("k3s"),
            _ => None,
          };
          services::follow_machine_logs(&name, unit, request.timestamps, stream, cx)
        });
        Some(LogsPane::open(
          services.into_iter().map(SharedString::from).collect(),
          false,
          start,
          cx,
        ))
      }
      DetailTab::Terminal => {
        let start: StartShell = Rc::new(move |_, cx| {
          let is_running = docker_state(cx)
            .read(cx)
            .colima_vms()
            .any(|vm| vm.name == name && vm.status.is_running());
          if is_running {
            Ok(TerminalSessionType::colima_ssh(Some(name.clone())))
          } else {
            Err("Start the machine to open a terminal in it.".into())
          }
        });
        Some(ShellPane::open(Vec::new(), start, cx))
      }
      DetailTab::Files => Some(FilesPane::open(MachineFiles(name), window, cx)),
      DetailTab::Yaml => {
        let saved = name.clone();
        let source = YamlSource {
          load: Rc::new(move |cx| {
            let name = name.clone();
            services::ask_colima(cx, move || ColimaClient::read_config_text(&name))
          }),
          save: Rc::new(move |text, on_finish, cx| {
            services::save_machine_settings(saved.clone(), text, on_finish, cx);
          }),
          unchanged: "Changes apply when the machine starts",
          apply: "Save",
        };
        Some(YamlPane::open(source, window, cx))
      }
      _ => None,
    }
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).machines.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).machines_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_machines(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Machine(MachineId::Host) => Some("host/".into()),
      Selection::Machine(MachineId::Colima(name)) => Some(name.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |machine| Selection::Machine(Machine::id(machine)));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::MachinesUpdated
        | StateChanged::RuntimeSwitched { .. }
        | StateChanged::SelectionChanged
        | StateChanged::ViewChanged
    )
  }

  fn take_requested_tab(&self, cx: &mut App) -> Option<DetailTab> {
    services::take_requested_tab(&Resource::id(self), cx)
  }
}

struct MachineFiles(String);

impl FileSource for MachineFiles {
  fn list(&self, path: String, cx: &mut App) -> Task<anyhow::Result<Vec<FileEntry>>> {
    let name = self.0.clone();
    services::ask_colima(cx, move || ColimaClient::list_files(&name, &path))
  }

  fn read(&self, path: String, cx: &mut App) -> Task<anyhow::Result<String>> {
    let name = self.0.clone();
    services::ask_colima(cx, move || ColimaClient::read_file(&name, &path, 10_000))
  }

  fn resolve(&self, path: String, cx: &mut App) -> Task<anyhow::Result<(String, bool)>> {
    let name = self.0.clone();
    services::ask_colima(cx, move || {
      let target = ColimaClient::resolve_symlink(&name, &path)?;
      let is_dir = ColimaClient::is_directory(&name, &target)?;
      Ok((target, is_dir))
    })
  }

  fn can_open_in_editor(&self) -> bool {
    true
  }

  fn open_in_editor(&self, path: &str, _is_dir: bool, cx: &mut App) {
    services::open_machine_in_editor(&self.0, path, cx);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_script_is_named_after_what_it_does() {
    assert_eq!(
      summary("#!/bin/sh\n\n# Tools\n  apt-get install jq\nexit"),
      "apt-get install jq"
    );
    assert_eq!(summary("#!/bin/sh\n"), "empty");
  }

  #[test]
  fn sizes_have_no_needless_decimals() {
    assert_eq!(gigabytes(24 << 30).label(), "24 GiB");
    assert_eq!(gigabytes((4 << 30) + (1 << 29)).label(), "4.5 GiB");
  }
}
