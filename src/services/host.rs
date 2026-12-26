//! The Docker engine that runs on this computer itself, as it does on Linux.

use dockside_core::docker::{DaemonConfig, DaemonConfigFile};
use dockside_core::process::stream_command;
use gpui_kit::{App, Task};

use super::{Tokio, finish_operation, finish_operation_with, load_initial_data, start_task};
use crate::state::docker_state;

/// Where the engine on this computer keeps its configuration.
pub fn daemon_config_file(cx: &App) -> DaemonConfigFile {
  let info = docker_state(cx).read(cx).docker_info.as_ref();
  DaemonConfigFile::of(info.map_or("", |info| info.docker_socket.as_str()))
}

/// systemd asks for the password itself, in a window, when it needs one.
fn systemctl(verb: &'static str, cx: &mut App) -> Task<Result<anyhow::Result<()>, tokio::task::JoinError>> {
  let is_rootless = matches!(daemon_config_file(cx), DaemonConfigFile::Rootless(_));
  Tokio::spawn(cx, async move {
    let mut command = tokio::process::Command::new("systemctl");
    if is_rootless {
      command.arg("--user");
    }
    stream_command(command.args([verb, "docker"]), |_| {}).await
  })
}

pub fn restart_docker_daemon(cx: &mut App) {
  let task = start_task(cx, "Restarting Docker");
  let work = systemctl("restart", cx);
  finish_operation(
    cx,
    task,
    work,
    "Restarted Docker",
    "Couldn't restart Docker",
    |(), cx| {
      load_initial_data(cx);
    },
  );
}

pub fn start_docker_daemon(cx: &mut App) {
  let task = start_task(cx, "Starting Docker");
  let work = systemctl("start", cx);
  finish_operation(cx, task, work, "Started Docker", "Couldn't start Docker", |(), cx| {
    load_initial_data(cx);
  });
}

/// `on_finish` is told whether it was saved.
pub fn save_daemon_config(
  file: DaemonConfigFile,
  config: DaemonConfig,
  restart: bool,
  on_finish: impl FnOnce(bool, &mut App) + 'static,
  cx: &mut App,
) {
  let task = start_task(cx, "Saving the engine's settings");
  let work = Tokio::spawn(cx, async move {
    tokio::task::spawn_blocking(move || file.write(&config)).await?
  });
  let done = if restart {
    "Saved the engine's settings"
  } else {
    "Saved. Docker uses the new settings once it restarts"
  };
  let failed = "Couldn't save the engine's settings";
  finish_operation_with(cx, task, work, done, failed, move |saved, cx| {
    if saved.is_some() && restart {
      restart_docker_daemon(cx);
    }
    on_finish(saved.is_some(), cx);
  });
}
