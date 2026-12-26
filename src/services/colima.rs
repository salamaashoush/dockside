//! What can be done to Colima machines.

use std::process::Command;
use std::sync::Arc;

use dockside_core::colima::{
  ColimaClient, ColimaConfig, MachineId, MachineUsage, ProvisionScript, USAGE_SCRIPT, UsageReader,
};
use dockside_core::process::{docker_cmd, kubectl_cmd, stream_command};
use gpui_kit::{App, Task};
use tokio::sync::mpsc::{Sender, UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::kubernetes::reload_clusters;
use super::task_manager::set_task_progress;
use super::{Tokio, finish_operation, finish_operation_with, is_demo, report_failure, report_success, start_task};
use crate::state::{LoadState, MachineDetails, StateChanged, docker_state, settings_state};
use dockside_core::logs::LogChunk;

/// Run something that takes a machine a while. The machine counts as busy
/// until it ends, and nothing else can be started on it.
fn operate<Fut>(
  name: &str,
  doing: &'static str,
  done: &str,
  failure: &str,
  cx: &mut App,
  work: impl FnOnce(String, UnboundedSender<String>) -> Fut,
) where
  Fut: Future<Output = anyhow::Result<()>> + Send + 'static,
{
  if is_demo() {
    return;
  }
  let name = name.to_string();
  let state = docker_state(cx);
  if let Some(busy) = state.read(cx).busy_machines.get(&name) {
    report_failure(format!("{name} is busy: {}", busy.to_lowercase()), cx);
    return;
  }
  state.update(cx, |state, cx| {
    state.busy_machines.insert(name.clone(), doing);
    cx.emit(StateChanged::MachinesUpdated);
  });

  let task_id = start_task(cx, format!("{doing} {name}..."));
  let (progress, mut messages) = unbounded_channel();
  let work = Tokio::spawn(cx, work(name.clone(), progress));
  cx.spawn(async move |cx| {
    while let Some(message) = messages.recv().await {
      cx.update(|cx| set_task_progress(cx, task_id, None, message));
    }
  })
  .detach();
  let (success, failure) = (format!("{done} {name}"), format!("Failed to {failure} {name}"));
  finish_operation_with(cx, task_id, work, success, failure, move |_, cx| {
    docker_state(cx).update(cx, |state, cx| {
      state.busy_machines.remove(&name);
      cx.emit(StateChanged::MachinesUpdated);
    });
    refresh_machines(cx);
    load_machine_details(&name, cx);
    // Its cluster comes, goes, and changes its port with it.
    reload_clusters(cx);
  });
}

/// [`operate`] with a single Colima command.
fn command(name: &str, args: &'static [&'static str], doing: &'static str, done: &str, failure: &str, cx: &mut App) {
  operate(name, doing, done, failure, cx, move |name, progress| async move {
    ColimaClient::run(&name, args, |message| drop(progress.send(message))).await
  });
}

pub fn start_machine(name: &str, cx: &mut App) {
  command(name, &["start"], "Starting", "Started", "start", cx);
}

pub fn stop_machine(name: &str, cx: &mut App) {
  command(name, &["stop"], "Stopping", "Stopped", "stop", cx);
}

pub fn restart_machine(name: &str, cx: &mut App) {
  command(name, &["restart"], "Restarting", "Restarted", "restart", cx);
}

/// Without `with_data`, containers, images and volumes stay on disk and are
/// back when a machine with this name is created again.
pub fn delete_machine(name: &str, with_data: bool, cx: &mut App) {
  let args: &[&str] = if with_data {
    &["delete", "--force", "--data"]
  } else {
    &["delete", "--force"]
  };
  command(name, args, "Deleting", "Deleted", "delete", cx);
}

/// Update the machine's container engine.
pub fn update_machine_runtime(name: &str, cx: &mut App) {
  command(
    name,
    &["update"],
    "Updating the engine of",
    "Updated the engine of",
    "update the engine of",
    cx,
  );
}

pub fn update_all_machines(cx: &mut App) {
  let running: Vec<String> = docker_state(cx)
    .read(cx)
    .colima_vms()
    .filter(|machine| machine.status.is_running())
    .map(|machine| machine.name.clone())
    .collect();
  if running.is_empty() {
    report_failure(
      "No machine is running, so there is no engine to update.".to_string(),
      cx,
    );
  }
  for name in running {
    update_machine_runtime(&name, cx);
  }
}

pub fn start_kubernetes(name: &str, cx: &mut App) {
  command(
    name,
    &["kubernetes", "start"],
    "Starting Kubernetes on",
    "Started Kubernetes on",
    "start Kubernetes on",
    cx,
  );
}

pub fn stop_kubernetes(name: &str, cx: &mut App) {
  command(
    name,
    &["kubernetes", "stop"],
    "Stopping Kubernetes on",
    "Stopped Kubernetes on",
    "stop Kubernetes on",
    cx,
  );
}

pub fn reset_kubernetes(name: &str, cx: &mut App) {
  command(
    name,
    &["kubernetes", "reset"],
    "Resetting Kubernetes on",
    "Reset Kubernetes on",
    "reset Kubernetes on",
    cx,
  );
}

pub fn create_machine(name: &str, config: ColimaConfig, cx: &mut App) {
  operate(name, "Creating", "Created", "create", cx, |name, progress| async move {
    ColimaClient::write_new_config(&name, &config)?;
    ColimaClient::run(&name, &["start"], |message| drop(progress.send(message))).await
  });
}

/// Change a machine's settings, and restart it if it runs so that they apply.
pub fn edit_machine(name: &str, config: ColimaConfig, cx: &mut App) {
  let is_running = is_running(name, cx);
  operate(
    name,
    "Changing",
    "Changed",
    "change",
    cx,
    move |name, progress| async move {
      ColimaClient::write_config(&name, &config)?;
      if is_running {
        restart(&name, &progress).await?;
      }
      Ok(())
    },
  );
}

/// Set a machine up with Kubernetes, creating it if there is none.
pub fn enable_kubernetes(name: &str, cx: &mut App) {
  let is_running = is_running(name, cx);
  operate(
    name,
    "Enabling Kubernetes on",
    "Enabled Kubernetes on",
    "enable Kubernetes on",
    cx,
    move |name, progress| async move {
      let mut config = if ColimaClient::config_path(&name).exists() {
        ColimaClient::read_config(&name)?
      } else {
        ColimaConfig::for_new_machine()
      };
      config.kubernetes.enabled = true;
      ColimaClient::write_config(&name, &config)?;
      if is_running {
        return restart(&name, &progress).await;
      }
      ColimaClient::run(&name, &["start"], |message| drop(progress.send(message))).await
    },
  );
}

/// `colima restart` starts with the settings from before.
async fn restart(name: &str, progress: &UnboundedSender<String>) -> anyhow::Result<()> {
  for step in ["stop", "start"] {
    ColimaClient::run(name, &[step], |message| drop(progress.send(message))).await?;
  }
  Ok(())
}

fn is_running(name: &str, cx: &App) -> bool {
  docker_state(cx)
    .read(cx)
    .colima_vms()
    .any(|machine| machine.name == name && machine.status.is_running())
}

/// Ask Colima something that is over quickly.
pub fn ask_colima<T: Send + 'static>(
  cx: &mut App,
  ask: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Task<anyhow::Result<T>> {
  let answer = Tokio::spawn(cx, async { tokio::task::spawn_blocking(ask).await? });
  cx.background_executor().spawn(async move { answer.await? })
}

pub fn refresh_machines(cx: &mut App) {
  if is_demo() {
    return;
  }
  let state = docker_state(cx);
  if !settings_state(cx).read(cx).settings.colima_enabled {
    state.update(cx, |state, cx| {
      state.set_colima_vms(Vec::new());
      cx.emit(StateChanged::MachinesUpdated);
    });
    return;
  }
  let listing = ask_colima(cx, ColimaClient::list);
  cx.spawn(async move |cx| {
    let result = listing.await;
    cx.update(|cx| {
      state.update(cx, |state, cx| {
        match result {
          Ok(machines) => state.set_colima_vms(machines),
          Err(err) => state.machines_state = LoadState::Error(format!("{err:#}")),
        }
        cx.emit(StateChanged::MachinesUpdated);
      });
    });
  })
  .detach();
}

/// Read what the list doesn't say: a machine's settings and its system.
pub fn load_machine_details(name: &str, cx: &mut App) {
  if is_demo() {
    return;
  }
  let name = name.to_string();
  let is_running = is_running(&name, cx);
  let state = docker_state(cx);
  let details = ask_colima(cx, {
    let name = name.clone();
    move || {
      Ok(MachineDetails {
        config: ColimaClient::read_config(&name).map_err(|err| format!("{err:#}")),
        os: if is_running {
          ColimaClient::get_os_info(&name).ok()
        } else {
          None
        },
      })
    }
  });
  cx.spawn(async move |cx| {
    if let Ok(details) = details.await {
      cx.update(|cx| {
        state.update(cx, |state, cx| {
          state.machine_details.insert(name, details);
          cx.emit(StateChanged::MachinesUpdated);
        });
      });
    }
  })
  .detach();
}

/// The context Colima gives a machine in Docker's and kubectl's configuration.
fn context_name(name: &str) -> String {
  if name == "default" {
    "colima".to_string()
  } else {
    format!("colima-{name}")
  }
}

/// Make `docker`, and `kubectl` if the machine has a cluster, use a machine
/// in every terminal.
pub fn set_default_machine(name: &str, has_kubernetes: bool, cx: &mut App) {
  if is_demo() {
    return;
  }
  let context = context_name(name);
  let task_id = start_task(cx, format!("Switching docker to {name}..."));
  let work = Tokio::spawn(cx, async move {
    let mut docker = docker_cmd();
    docker.args(["context", "use", &context]);
    stream_command(&mut docker.into(), |_| {}).await?;
    if has_kubernetes {
      let mut kubectl = kubectl_cmd();
      kubectl.args(["config", "use-context", &context]);
      stream_command(&mut kubectl.into(), |_| {}).await?;
    }
    anyhow::Ok(())
  });
  let tools = if has_kubernetes { "docker and kubectl" } else { "docker" };
  let (success, failure) = (
    format!("{tools} now use {name}"),
    format!("Failed to switch {tools} to {name}"),
  );
  finish_operation(cx, task_id, work, success, failure, |(), cx| reload_clusters(cx));
}

/// Delete downloads that no machine needs any more.
pub fn prune_cache(cx: &mut App) {
  let task_id = start_task(cx, "Deleting unused downloads...");
  let work = ask_colima(cx, ColimaClient::prune);
  let work = cx.background_executor().spawn(async move { Ok(work.await) });
  finish_operation(
    cx,
    task_id,
    work,
    "Deleted unused downloads",
    "Failed to delete unused downloads",
    |_, _| {},
  );
}

/// Run one of a machine's provision scripts now, and show what it printed.
pub fn run_provision_script(name: &str, script: ProvisionScript, cx: &mut App) {
  let task_id = start_task(cx, format!("Running a script on {name}..."));
  let target = name.to_string();
  let work = ask_colima(cx, move || {
    let as_root = script.mode != dockside_core::colima::ProvisionMode::User;
    ColimaClient::run_provision_script(&target, &script.script, as_root)
  });
  let work = cx.background_executor().spawn(async move { Ok(work.await) });
  finish_operation(
    cx,
    task_id,
    work,
    format!("Ran a script on {name}"),
    format!("The script failed on {name}"),
    |output: String, cx| {
      if !output.trim().is_empty() {
        report_success(output.trim().to_string(), cx);
      }
    },
  );
}

/// `time host unit[1]: text` as the time and the text, and the unit.
fn split_journal(line: &str) -> Option<(String, Arc<str>)> {
  let (at, rest) = line.split_once(' ')?;
  let (_, rest) = rest.split_once(' ')?;
  let (writer, text) = rest.split_once(": ")?;
  let unit = writer.split('[').next().unwrap_or(writer);
  Some((format!("{at} {text}"), unit.into()))
}

/// Write a machine's journal, or only what one service writes to it, into
/// `chunks` until the returned task is dropped.
pub fn follow_machine_logs(
  name: &str,
  unit: Option<&str>,
  chunks: Sender<LogChunk>,
  cx: &mut App,
) -> Task<anyhow::Result<()>> {
  let lines = settings_state(cx).read(cx).settings.max_log_lines;
  let of_unit = unit.map(|unit| format!("--unit {unit}")).unwrap_or_default();
  let script = format!("exec journalctl --follow --no-pager --lines {lines} --output short-iso-precise {of_unit}");
  let (name, has_unit) = (name.to_string(), unit.is_some());
  let (sender, mut written) = unbounded_channel();
  let work = Tokio::spawn(cx, async move {
    let follow = ColimaClient::follow(&name, &script, |line| drop(sender.send(line)));
    let pass_on = async {
      while let Some(line) = written.recv().await {
        let chunk = match split_journal(&line) {
          Some((line, _)) if has_unit => LogChunk::new(line),
          Some((line, unit)) => LogChunk::new(line).from_source(&unit),
          None => LogChunk::new(line),
        };
        if chunks.send(chunk).await.is_err() {
          break;
        }
      }
    };
    tokio::select! {
      result = follow => result,
      () = pass_on => Ok(()),
    }
  });
  cx.spawn(async move |_| work.await.unwrap_or_else(|err| Err(err.into())))
}

/// Open a folder or file of a machine in the user's editor, over SSH.
pub fn open_machine_in_editor(name: &str, path: &str, cx: &mut App) {
  let editor = settings_state(cx).read(cx).settings.external_editor.clone();
  let host = context_name(name);
  let mut command = Command::new(editor.command());
  if editor.supports_container_attach() {
    command.arg("--remote").arg(format!("ssh-remote+{host}")).arg(path);
  } else if editor.supports_ssh() {
    command.arg(format!("ssh://{host}{path}"));
  } else {
    report_failure(format!("{} can't open files on a machine", editor.display_name()), cx);
    return;
  }
  if let Err(err) = command.spawn() {
    report_failure(format!("Failed to open {}: {err}", editor.display_name()), cx);
  }
}

/// Save a machine's settings as the user wrote them, once they make sense.
pub fn save_machine_settings(
  name: String,
  text: String,
  on_finish: impl FnOnce(bool, &mut App) + 'static,
  cx: &mut App,
) {
  let task_id = start_task(cx, format!("Saving the settings of {name}..."));
  let target = name.clone();
  let work = ask_colima(cx, move || ColimaClient::write_config_text(&target, &text));
  let work = cx.background_executor().spawn(async move { Ok(work.await) });
  let (success, failure) = (
    format!("Saved the settings of {name}"),
    format!("Failed to save the settings of {name}"),
  );
  finish_operation_with(cx, task_id, work, success, failure, move |saved, cx| {
    on_finish(saved.is_some(), cx);
    load_machine_details(&name, cx);
  });
}

/// Measure a machine until the receiver is dropped. Ends with an error if
/// measuring does.
pub fn follow_machine_usage(machine: &MachineId, cx: &mut App) -> UnboundedReceiver<anyhow::Result<MachineUsage>> {
  let (sender, samples) = unbounded_channel();
  let machine = machine.clone();
  Tokio::spawn(cx, async move {
    let mut reader = UsageReader::default();
    let on_line = |line: String| {
      if let Some(sample) = reader.read(&line) {
        sender.send(Ok(sample)).ok();
      }
    };
    let measuring = async {
      match &machine {
        MachineId::Colima(name) => ColimaClient::follow(name, USAGE_SCRIPT, on_line).await,
        MachineId::Host => {
          let mut shell = tokio::process::Command::new("sh");
          stream_command(shell.args(["-c", USAGE_SCRIPT]), on_line).await
        }
      }
    };
    tokio::select! {
      result = measuring => {
        let reason = result.err().unwrap_or_else(|| anyhow::anyhow!("The connection ended"));
        sender.send(Err(reason)).ok();
      }
      () = sender.closed() => {}
    }
  })
  .detach();
  samples
}
