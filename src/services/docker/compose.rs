//! Docker Compose projects, driven through the Compose command.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dockside_core::docker::ComposeProject;
use dockside_core::process::stream_command;
use gpui_kit::{App, Task};
use tokio::process::Command;

use super::containers::refresh_containers;
use crate::services::{ask_docker, finish_operation, start_task, with_docker};
use crate::state::settings_state;
use crate::terminal::LogStream;

/// Aim Compose at a project. The files it was started from are named when they
/// are still here; without them Compose can manage what exists but not create
/// anything.
fn for_project(mut command: std::process::Command, project: &ComposeProject) -> Command {
  if !project.config_files.is_empty() && project.config_files.iter().all(|file| Path::new(file).exists()) {
    for file in &project.config_files {
      command.args(["--file", file]);
    }
  }
  if let Some(dir) = project.working_dir.as_deref().filter(|dir| Path::new(dir).is_dir()) {
    command.args(["--project-directory", dir]);
  }
  command.args(["--project-name", &project.name]);
  command.into()
}

fn run(project: ComposeProject, args: &'static [&'static str], doing: &str, done: &str, failure: &str, cx: &mut App) {
  let name = project.name.clone();
  let task_id = start_task(cx, format!("{doing} {name}..."));
  let work = with_docker(cx, move |docker| async move {
    stream_command(for_project(docker.compose()?, &project).args(args), |_| {}).await
  });
  finish_operation(
    cx,
    task_id,
    work,
    format!("{done} {name}"),
    format!("Failed to {failure} {name}"),
    |(), cx| refresh_containers(cx),
  );
}

/// Create what is missing and start everything.
pub fn compose_up(project: ComposeProject, cx: &mut App) {
  run(project, &["up", "--detach"], "Starting", "Started", "start", cx);
}

/// Stop the containers but keep them, so the project can be started again.
pub fn compose_stop(project: ComposeProject, cx: &mut App) {
  run(project, &["stop"], "Stopping", "Stopped", "stop", cx);
}

pub fn compose_restart(project: ComposeProject, cx: &mut App) {
  run(project, &["restart"], "Restarting", "Restarted", "restart", cx);
}

/// Fetch newer images and recreate the containers that use them.
pub fn compose_update(project: ComposeProject, cx: &mut App) {
  run(
    project,
    &["up", "--detach", "--pull", "always"],
    "Updating",
    "Updated",
    "update",
    cx,
  );
}

/// Remove the project's containers and networks. Compose finds them by name.
pub fn compose_down(name: String, cx: &mut App) {
  let project = ComposeProject {
    name,
    ..ComposeProject::default()
  };
  run(project, &["down"], "Taking down", "Took down", "take down", cx);
}

/// Start a project from a Compose file. Compose names it after its folder
/// unless the file says otherwise.
pub fn compose_open(file: PathBuf, cx: &mut App) {
  let label = file.display().to_string();
  let task_id = start_task(cx, format!("Starting {label}..."));
  let work = with_docker(cx, move |docker| async move {
    let mut command = Command::from(docker.compose()?);
    command.arg("--file").arg(&file).args(["up", "--detach"]);
    stream_command(&mut command, |_| {}).await
  });
  finish_operation(
    cx,
    task_id,
    work,
    format!("Started {label}"),
    format!("Failed to start {label}"),
    |(), cx| refresh_containers(cx),
  );
}

/// Write what a command prints into `stream` until it ends or the task is
/// dropped, which also ends the command.
fn follow(
  project: ComposeProject,
  args: Vec<String>,
  ending: &'static str,
  stream: Arc<LogStream>,
  cx: &mut App,
) -> Task<()> {
  let feedback = Arc::clone(&stream);
  let work = ask_docker(cx, move |docker| async move {
    stream_command(for_project(docker.compose()?, &project).args(args), |line| {
      stream.feed_bytes(line.replace('\n', "\r\n").into_bytes());
    })
    .await
  });
  cx.spawn(async move |_| {
    let ending = match work.await {
      Ok(()) => ending.to_string(),
      Err(err) => format!("{err:#}"),
    };
    feedback.feed_bytes(format!("\r\n\x1b[2m{ending}\x1b[0m\r\n").into_bytes());
  })
}

/// Follow the logs of one service, or of all of them together.
pub fn follow_compose_logs(
  project: ComposeProject,
  service: Option<String>,
  timestamps: bool,
  stream: Arc<LogStream>,
  cx: &mut App,
) -> Task<()> {
  let tail = settings_state(cx).read(cx).settings.max_log_lines;
  let mut args = vec!["--ansi".to_string(), "always".to_string()];
  args.extend(["logs", "--follow", "--tail"].map(String::from));
  args.push(tail.to_string());
  if timestamps {
    args.push("--timestamps".to_string());
  }
  args.extend(service);
  follow(project, args, "End of logs", stream, cx)
}

/// Rebuild and sync services as their files change, for as long as the
/// returned task is kept.
pub fn compose_watch(
  project: ComposeProject,
  profile: Option<String>,
  stream: Arc<LogStream>,
  cx: &mut App,
) -> Task<()> {
  let mut args = Vec::new();
  if let Some(profile) = profile {
    args.extend(["--profile".to_string(), profile]);
  }
  args.push("watch".to_string());
  follow(project, args, "No longer watching", stream, cx)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn arguments(project: &ComposeProject) -> Vec<String> {
    for_project(std::process::Command::new("compose"), project)
      .as_std()
      .get_args()
      .map(|arg| arg.to_string_lossy().into_owned())
      .collect()
  }

  #[test]
  fn files_that_are_gone_are_not_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("compose.yaml").display().to_string();
    let mut project = ComposeProject {
      name: "shop".into(),
      working_dir: Some(dir.path().display().to_string()),
      config_files: vec![file.clone()],
      ..ComposeProject::default()
    };
    assert!(!arguments(&project).contains(&"--file".to_string()));

    std::fs::write(&file, "services: {}").unwrap();
    assert_eq!(arguments(&project)[..2], ["--file".to_string(), file]);

    project.working_dir = Some("/nonexistent/shop".into());
    assert!(!arguments(&project).contains(&"--project-directory".to_string()));
  }
}
