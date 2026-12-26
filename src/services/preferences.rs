//! Changing settings, and what has to happen for a change to take effect.

use gpui_kit::component::theme::ThemeRegistry;
use std::path::PathBuf;
use std::process::Stdio;

use dockside_core::colima::ColimaClient;
use dockside_core::process::{choose_binaries, colima_cmd};
use gpui_kit::{App, SharedString, WindowAppearance};

use super::{
  apply_dns_settings, bootstrap, dns, end_task, grant_low_ports, has_low_ports_grant, install_dns_resolver,
  install_local_ca, is_bootstrapped, is_local_ca_installed, proxy, refresh_all_kinds, refresh_namespaces,
  refresh_nodes, reload_clusters, report_failure, report_success, revoke_low_ports, start_task, uninstall_bootstrap,
  uninstall_dns_resolver, uninstall_local_ca,
};
use crate::state::{AppSettings, SettingsChanged, StateChanged, docker_state, settings_state};

pub fn change_settings(cx: &mut App, change: impl FnOnce(&mut AppSettings)) {
  let saved = settings_state(cx).update(cx, |state, cx| {
    change(&mut state.settings);
    cx.emit(SettingsChanged::SettingsUpdated);
    state.settings.save()
  });
  if let Err(err) = saved {
    report_failure(format!("Couldn't save settings: {err:#}"), cx);
  }
}

/// The system may have turned dark or light.
pub fn apply_theme(cx: &mut App) {
  let is_dark = is_dark(cx);
  let settings = &settings_state(cx).read(cx).settings;
  let text_size = settings.text_size;
  let name = SharedString::from(settings.theme_for(is_dark).theme_name().to_string());
  if let Some(config) = ThemeRegistry::global(cx).themes().get(&name).cloned() {
    crate::ui::theme::apply(&config, cx);
  }
  crate::ui::theme::set_text_size(text_size, cx);
}

pub fn is_dark(cx: &App) -> bool {
  matches!(
    cx.window_appearance(),
    WindowAppearance::Dark | WindowAppearance::VibrantDark
  )
}

pub fn preferred_shell(cx: &App) -> Option<String> {
  let shell = &settings_state(cx).read(cx).settings.container_shell;
  (!shell.is_empty()).then(|| shell.clone())
}

pub fn apply_tool_paths(cx: &mut App) {
  let paths = &settings_state(cx).read(cx).settings.tool_paths;
  let paths = paths.iter().map(|(name, path)| (name.clone(), PathBuf::from(path)));
  choose_binaries(paths.collect());
}

/// Start the chosen machine along with the app, if that is wanted.
pub fn start_machine_with_app(cx: &mut App) {
  let settings = &settings_state(cx).read(cx).settings;
  if !settings.colima_enabled || !settings.colima_starts_with_app {
    return;
  }
  let name = settings.default_colima_profile.clone();
  let machines = cx.background_executor().spawn(async { ColimaClient::list_briefly() });
  cx.spawn(async move |cx| {
    let machines = machines.await.unwrap_or_default();
    let is_stopped = machines.iter().any(|vm| vm.name == name && !vm.status.is_running());
    if is_stopped {
      cx.update(|cx| super::start_machine(&name, cx));
    }
  })
  .detach();
}

/// Stop the chosen machine as the app quits, if that is wanted. That takes
/// longer than the app may, so it goes on without it.
pub fn stop_machine_with_app(cx: &App) {
  let settings = &settings_state(cx).read(cx).settings;
  if !settings.colima_enabled || !settings.colima_stops_with_app {
    return;
  }
  let stopping = colima_cmd()
    .args(["stop", "--profile", &settings.default_colima_profile])
    .current_dir("/")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn();
  if let Err(err) = stopping {
    tracing::warn!("stopping the machine: {err}");
  }
}

/// Everything may be different: take all of it into account.
pub fn replace_settings(settings: AppSettings, cx: &mut App) {
  let before = settings_state(cx).read(cx).settings.shortcuts.clone();
  change_settings(cx, |current| *current = settings);
  crate::keybindings::rebind(&before, cx);
  apply_theme(cx);
  apply_tool_paths(cx);
  super::load_initial_data(cx);
  apply_kubernetes(cx);
}

/// Kubernetes was turned on or off, or is configured elsewhere now.
pub fn apply_kubernetes(cx: &mut App) {
  if settings_state(cx).read(cx).settings.kubernetes_enabled {
    reload_clusters(cx);
    refresh_namespaces(cx);
    refresh_nodes(cx);
    refresh_all_kinds(cx);
  } else {
    super::watch_cluster(cx);
  }
}

/// Run `work`, which may ask for a password and wait for it, and then say how
/// it went.
fn run_setup(
  task: &'static str,
  done: &'static str,
  failed: &'static str,
  work: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
  on_success: impl FnOnce(&mut App) + 'static,
  cx: &mut App,
) {
  let task = start_task(cx, task);
  let work = cx.background_executor().spawn(async move { work() });
  cx.spawn(async move |cx| {
    let result = work.await;
    cx.update(|cx| {
      end_task(cx, task);
      match result {
        Ok(()) => {
          on_success(cx);
          report_success(done.into(), cx);
        }
        Err(err) => report_failure(format!("{failed}: {err:#}"), cx),
      }
      // Settings shows what is installed.
      docker_state(cx).update(cx, |_, cx| cx.emit(StateChanged::ContainerDetailsUpdated));
    });
  })
  .detach();
}

/// Everything local DNS needs on this machine. Skips what is there.
fn install(suffix: &str, port: u16) -> anyhow::Result<()> {
  if !is_bootstrapped() {
    bootstrap(suffix, port)?;
  }
  if !is_local_ca_installed() {
    install_local_ca()?;
  }
  if !has_low_ports_grant() {
    grant_low_ports()?;
  }
  install_dns_resolver(suffix, port)
}

pub fn enable_local_dns(cx: &mut App) {
  let settings = &settings_state(cx).read(cx).settings;
  let (suffix, port) = (settings.dns_suffix.clone(), settings.dns_port);
  run_setup(
    "Setting up local DNS",
    "Local DNS is on",
    "Couldn't set up local DNS",
    move || install(&suffix, port),
    |cx| {
      change_settings(cx, |settings| settings.dns_enabled = true);
      apply_dns_settings(cx);
      if !dns::manager(cx).is_running() || !proxy::manager(cx).is_running() {
        report_failure("Local DNS didn't start. Another program may use its ports.".into(), cx);
      }
    },
    cx,
  );
}

/// Stop answering. What was installed stays, so turning it on again is quick.
pub fn disable_local_dns(cx: &mut App) {
  let suffix = settings_state(cx).read(cx).settings.dns_suffix.clone();
  change_settings(cx, |settings| settings.dns_enabled = false);
  apply_dns_settings(cx);
  run_setup(
    "Turning off local DNS",
    "Local DNS is off",
    "Local DNS is off, but this system still sends its names to it",
    move || uninstall_dns_resolver(&suffix),
    |_| {},
    cx,
  );
}

pub fn repair_local_dns(cx: &mut App) {
  let settings = &settings_state(cx).read(cx).settings;
  let (suffix, port) = (settings.dns_suffix.clone(), settings.dns_port);
  run_setup(
    "Repairing local DNS",
    "Set up local DNS again",
    "Couldn't repair local DNS",
    move || {
      bootstrap(&suffix, port)?;
      install(&suffix, port)
    },
    apply_dns_settings,
    cx,
  );
}

/// Take everything local DNS installed off this machine.
pub fn uninstall_local_dns(cx: &mut App) {
  let suffix = settings_state(cx).read(cx).settings.dns_suffix.clone();
  change_settings(cx, |settings| settings.dns_enabled = false);
  apply_dns_settings(cx);
  run_setup(
    "Uninstalling local DNS",
    "Uninstalled local DNS",
    "Couldn't uninstall all of local DNS",
    move || {
      // The helper does the others, so it goes last.
      uninstall_dns_resolver(&suffix)?;
      if is_local_ca_installed() {
        uninstall_local_ca()?;
      }
      if has_low_ports_grant() {
        revoke_low_ports()?;
      }
      uninstall_bootstrap()
    },
    |_| {},
    cx,
  );
}
