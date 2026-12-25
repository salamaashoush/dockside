//! The Docker engine that runs on this computer itself, as it does on Linux.

use dockside_core::process::stream_command;
use gpui_kit::App;

use super::{Tokio, finish_operation, start_task};

/// systemd asks for the password itself, in a window, when it needs one.
pub fn restart_docker_daemon(cx: &mut App) {
  let task_id = start_task(cx, "Restarting Docker...");
  let work = Tokio::spawn(cx, async {
    let mut restart = tokio::process::Command::new("systemctl");
    stream_command(restart.args(["restart", "docker"]), |_| {}).await
  });
  finish_operation(
    cx,
    task_id,
    work,
    "Restarted Docker",
    "Failed to restart Docker",
    |(), _| {},
  );
}
