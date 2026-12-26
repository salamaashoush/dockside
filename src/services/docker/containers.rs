//! Container operations

use std::sync::Arc;

use gpui_kit::{App, Task};

use crate::services::{ask_docker, end_task, finish_operation, start_task, with_docker};
use crate::state::{ContainerUsage, SettingsChanged, StateChanged, UsageTotal, docker_state, settings_state};
use crate::terminal::LogStream;
use dockside_core::docker::{ContainerCreateConfig, ContainerFlags};

use super::super::core::{DispatcherEvent, dispatcher};

pub fn start_container(id: String, cx: &mut App) {
  let task_id = start_task(cx, "Starting container...".to_string());

  let tokio_task = with_docker(cx, move |docker| async move { docker.start_container(&id).await });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Container started",
    "Failed to start container",
    |(), cx| refresh_containers(cx),
  );
}

pub fn stop_container(id: String, cx: &mut App) {
  let task_id = start_task(cx, "Stopping container...".to_string());

  let tokio_task = with_docker(cx, move |docker| async move { docker.stop_container(&id).await });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Container stopped",
    "Failed to stop container",
    |(), cx| refresh_containers(cx),
  );
}

pub fn restart_container(id: String, cx: &mut App) {
  let task_id = start_task(cx, "Restarting container...".to_string());

  let tokio_task = with_docker(cx, move |docker| async move { docker.restart_container(&id).await });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Container restarted",
    "Failed to restart container",
    |(), cx| refresh_containers(cx),
  );
}

pub fn delete_container(id: String, cx: &mut App) {
  let task_id = start_task(cx, "Deleting container...".to_string());

  let tokio_task = with_docker(
    cx,
    move |docker| async move { docker.remove_container(&id, true).await },
  );

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Container deleted",
    "Failed to delete container",
    |(), cx| refresh_containers(cx),
  );
}

pub fn pause_container(id: String, cx: &mut App) {
  let task_id = start_task(cx, "Pausing container...".to_string());

  let tokio_task = with_docker(cx, move |docker| async move { docker.pause_container(&id).await });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Container paused",
    "Failed to pause container",
    |(), cx| refresh_containers(cx),
  );
}

pub fn unpause_container(id: String, cx: &mut App) {
  let task_id = start_task(cx, "Resuming container...".to_string());

  let tokio_task = with_docker(cx, move |docker| async move { docker.unpause_container(&id).await });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Container resumed",
    "Failed to resume container",
    |(), cx| refresh_containers(cx),
  );
}

pub fn kill_container(id: String, cx: &mut App) {
  let task_id = start_task(cx, "Killing container...".to_string());

  let tokio_task = with_docker(cx, move |docker| async move { docker.kill_container(&id, None).await });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Container killed",
    "Failed to kill container",
    |(), cx| refresh_containers(cx),
  );
}

pub fn rename_container(id: String, new_name: String, cx: &mut App) {
  let task_id = start_task(cx, "Renaming container...".to_string());

  let tokio_task = with_docker(cx, move |docker| async move {
    docker.rename_container(&id, &new_name).await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Container renamed",
    "Failed to rename container",
    |(), cx| refresh_containers(cx),
  );
}

pub fn commit_container(
  id: String,
  repo: String,
  tag: String,
  comment: Option<String>,
  author: Option<String>,
  cx: &mut App,
) {
  let task_id = start_task(cx, "Committing container...".to_string());
  let disp = dispatcher(cx);

  let tokio_task = with_docker(cx, move |docker| async move {
    docker
      .commit_container(&id, &repo, &tag, comment.as_deref(), author.as_deref())
      .await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    cx.update(|cx| match result {
      Ok(Ok(image_id)) => {
        end_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Container committed as image: {}", &image_id[..12.min(image_id.len())]),
          });
        });
        super::images::refresh_images(cx);
      }
      Ok(Err(e)) => {
        end_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Failed to commit container: {e}"),
          });
        });
      }
      Err(join_err) => {
        end_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Task failed: {join_err}"),
          });
        });
      }
    });
  })
  .detach();
}

pub fn cp_to_container(id: String, src_path: std::path::PathBuf, dest_path: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Copying {} into container...", src_path.display()));
  let label = src_path.display().to_string();

  let tokio_task = with_docker(cx, move |docker| async move {
    docker.cp_to_container(&id, &src_path, &dest_path).await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Copied {label} into container"),
    "Copy to container failed",
    |(), _| {},
  );
}

pub fn cp_from_container(id: String, src_path: String, dest_dir: std::path::PathBuf, cx: &mut App) {
  let task_id = start_task(cx, format!("Copying {src_path} from container..."));
  let dest_label = dest_dir.display().to_string();

  let tokio_task = with_docker(cx, move |docker| async move {
    docker.cp_from_container(&id, &src_path, &dest_dir).await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Copied to {dest_label}"),
    "Copy from container failed",
    |(), _| {},
  );
}

pub fn export_container(id: String, output_path: String, cx: &mut App) {
  let task_id = start_task(cx, "Exporting container...".to_string());

  let tokio_task = with_docker(cx, move |docker| async move {
    docker.export_container(&id, &output_path).await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Container exported",
    "Failed to export container",
    |(), _| {},
  );
}

pub fn refresh_containers(cx: &mut App) {
  super::refresh_list(
    cx,
    |docker| async move { docker.list_containers(true).await },
    |state| (&mut state.containers, &mut state.containers_state),
    StateChanged::ContainersUpdated,
  );
}

pub fn toggle_kubernetes_containers(cx: &mut App) {
  settings_state(cx).update(cx, |state, cx| {
    let shown = &mut state.settings.show_kubernetes_containers;
    *shown = !*shown;
    if let Err(err) = state.settings.save() {
      tracing::warn!("saving settings: {err}");
    }
    cx.emit(SettingsChanged::SettingsUpdated);
  });
  docker_state(cx).update(cx, |_, cx| cx.emit(StateChanged::ContainersUpdated));
}

const USAGE_SAMPLES: usize = 60;

/// Ask the engine what takes how much space. It has to look at every file, so
/// this is not for repeating.
pub fn refresh_disk_usage(cx: &mut App) {
  let measured = ask_docker(cx, |docker| async move { docker.get_disk_usage().await });
  cx.spawn(async move |cx| {
    if let Ok(measured) = measured.await {
      cx.update(|cx| {
        docker_state(cx).update(cx, |state, cx| {
          state.disk_usage = Some(measured);
          cx.emit(StateChanged::ContainerDetailsUpdated);
        });
      });
    }
  })
  .detach();
}

/// Measure every running container.
pub fn refresh_container_usage(cx: &mut App) {
  let measured = ask_docker(cx, |docker| async move { docker.get_all_container_stats().await });
  cx.spawn(async move |cx| {
    // Without a measurement the last one stands.
    let Ok(measured) = measured.await else { return };
    cx.update(|cx| {
      docker_state(cx).update(cx, |state, cx| {
        let mut total = UsageTotal::default();
        let mut is_compared = false;
        state.container_usage.clear();
        for stats in &measured.container_stats {
          let rate = state.container_sampler.sample(stats);
          let usage = ContainerUsage {
            cpu_percent: rate.map(|rate| rate.cpu_percent),
            memory: stats.memory_usage,
            network: rate.map(|rate| rate.network_bytes_per_sec),
            disk: rate.map(|rate| rate.disk_bytes_per_sec),
          };
          is_compared |= rate.is_some();
          let rate = rate.unwrap_or_default();
          total.cpu_percent += rate.cpu_percent;
          total.memory += usage.memory;
          total.network += rate.network_bytes_per_sec;
          total.disk += rate.disk_bytes_per_sec;
          state.container_usage.insert(stats.id.clone(), usage);
        }
        let usage = &state.container_usage;
        state.container_sampler.retain(|id| usage.contains_key(id));
        // The first measurement has nothing to be compared with.
        if is_compared {
          state.usage_totals.push_back(total);
          if state.usage_totals.len() > USAGE_SAMPLES {
            state.usage_totals.pop_front();
          }
        }
        cx.emit(StateChanged::ContainerDetailsUpdated);
      });
    });
  })
  .detach();
}

/// Load what the list doesn't say about a container.
pub fn inspect_container_extras(id: String, cx: &mut App) {
  let container = id.clone();
  let extras = ask_docker(
    cx,
    move |docker| async move { docker.container_extras(&container).await },
  );
  cx.spawn(async move |cx| match extras.await {
    Ok(extras) => cx.update(|cx| {
      docker_state(cx).update(cx, |state, cx| {
        state.container_extras.insert(id, extras);
        cx.emit(StateChanged::ContainerDetailsUpdated);
      });
    }),
    Err(err) => tracing::debug!("Failed to inspect container {id}: {err:#}"),
  })
  .detach();
}

/// Follow a container's logs into `stream` until the returned task is dropped.
pub fn follow_container_logs(id: &str, timestamps: bool, stream: Arc<LogStream>, cx: &mut App) -> Task<()> {
  #[cfg(feature = "driver")]
  if crate::services::is_demo() {
    crate::demo::write_logs(&stream);
  }
  let id = id.to_string();
  let tail = settings_state(cx).read(cx).settings.max_log_lines;
  let feedback = Arc::clone(&stream);
  let follow = ask_docker(cx, move |docker| async move {
    let (sender, mut chunks) = tokio::sync::mpsc::channel(256);
    let write = async {
      while let Some(chunk) = chunks.recv().await {
        stream.feed_bytes(chunk);
      }
    };
    let (result, ()) = tokio::join!(docker.stream_container_logs(&id, Some(tail), timestamps, sender), write);
    result
  });
  cx.spawn(async move |_| {
    let ending = match follow.await {
      Ok(()) => "End of logs".to_string(),
      Err(err) => format!("{err:#}"),
    };
    feedback.feed_bytes(format!("\r\n\x1b[2m{ending}\x1b[0m\r\n").into_bytes());
  })
}

pub fn create_container(options: crate::ui::docker::create_container::CreateContainerOptions, cx: &mut App) {
  let image_name = options.image.clone();
  let start_after = options.start_after_create;
  let task_id = start_task(cx, format!("Creating container from {image_name}..."));

  let tokio_task = with_docker(cx, move |docker| async move {
    // Ensure image exists locally, pull if necessary
    docker
      .ensure_image(&options.image, options.platform.as_docker_arg())
      .await?;

    // Parse command and entrypoint if provided
    let command: Option<Vec<String>> = options
      .command
      .as_ref()
      .map(|c| c.split_whitespace().map(String::from).collect());
    let entrypoint: Option<Vec<String>> = options
      .entrypoint
      .as_ref()
      .map(|e| e.split_whitespace().map(String::from).collect());

    let config = ContainerCreateConfig {
      image: options.image,
      name: options.name,
      platform: options.platform.as_docker_arg().map(String::from),
      command,
      entrypoint,
      working_dir: options.workdir,
      restart_policy: options.restart_policy.as_docker_arg().map(String::from),
      flags: ContainerFlags {
        auto_remove: options.remove_after_stop,
        privileged: options.privileged,
        read_only: options.read_only,
        init: options.docker_init,
      },
      env_vars: options.env_vars,
      ports: options.ports,
      volumes: options.volumes,
      network: options.network,
      hostname: options.hostname,
      labels: options.labels,
      cpus: options.cpus,
      memory_bytes: options.memory_bytes,
      memory_swap_bytes: options.memory_swap_bytes,
      pids_limit: options.pids_limit,
      healthcheck_cmd: options.healthcheck_cmd,
      healthcheck_interval_ns: options.healthcheck_interval_ns,
      healthcheck_timeout_ns: options.healthcheck_timeout_ns,
      healthcheck_start_period_ns: options.healthcheck_start_period_ns,
      healthcheck_retries: options.healthcheck_retries,
    };

    let container_id = docker.create_container(config).await?;

    // Start the container if requested
    if start_after {
      docker.start_container(&container_id).await?;
    }

    Ok::<_, anyhow::Error>(())
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Container created from {image_name}"),
    "Failed to create container",
    |(), cx| refresh_containers(cx),
  );
}

/// Open a container path in an external editor (VS Code, Cursor, or Zed)
///
/// For VS Code and Cursor, uses the Dev Containers extension to attach to the running container.
/// For Zed, uses SSH remote connection if the container exposes SSH port.
///
/// # Arguments
/// * `container_name` - The container name to attach to
/// * `path` - The path inside the container to open
/// * `is_directory` - Whether the path is a directory (true) or file (false)
/// * `ssh_port` - Optional SSH host port if the container exposes SSH (port 22)
pub fn open_container_in_editor(
  container_name: &str,
  path: &str,
  is_directory: bool,
  ssh_port: Option<u16>,
  cx: &mut App,
) {
  use crate::state::{ExternalEditor, settings_state};
  use std::process::Command;

  let settings = settings_state(cx).read(cx);
  let editor = settings.settings.external_editor.clone();
  let disp = dispatcher(cx);

  // Handle VS Code / Cursor with Dev Containers
  if editor.supports_container_attach() {
    // Build the remote URI for VS Code / Cursor
    // Format: attached-container+<hex-encoded-json-config>/<path>
    // The JSON config must contain containerName with leading slash
    // Container names in Docker sometimes have leading slash, sometimes not - normalize to include it
    let normalized_name = if container_name.starts_with('/') {
      container_name.to_string()
    } else {
      format!("/{container_name}")
    };
    let config_json = format!("{{\"containerName\":\"{normalized_name}\"}}");
    let config_hex = hex::encode(config_json);
    let remote_uri = format!("attached-container+{config_hex}{path}");

    let command = editor.command();

    // Use --folder-uri for directories, --file-uri for files
    let uri_arg = if is_directory { "--folder-uri" } else { "--file-uri" };

    // Spawn the command in background
    let result = Command::new(command)
      .arg(uri_arg)
      .arg(format!("vscode-remote://{remote_uri}"))
      .spawn();

    match result {
      Ok(_) => {
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Opening container in {}", editor.display_name()),
          });
        });
      }
      Err(e) => {
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Failed to open {}: {e}", editor.display_name()),
          });
        });
      }
    }
    return;
  }

  // Handle Zed - requires SSH since it doesn't support attaching to arbitrary containers
  // Note: Zed supports Dev Containers for projects with devcontainer.json, but not
  // arbitrary container attachment like VS Code's "Attach to Running Container"
  if matches!(editor, ExternalEditor::Zed) {
    let Some(port) = ssh_port else {
      disp.update(cx, |_, cx| {
        cx.emit(DispatcherEvent::TaskFailed {
          error: "Container does not expose SSH port (22). Zed requires SSH for container access. \
                  Consider using VS Code or Cursor which support direct container attachment."
            .to_string(),
        });
      });
      return;
    };

    // Build SSH URL for Zed: zed ssh://root@localhost:<port>/<path>
    let ssh_url = format!("ssh://root@localhost:{port}{path}");

    let result = Command::new(editor.command()).arg(ssh_url).spawn();

    match result {
      Ok(_) => {
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Opening container in {} via SSH", editor.display_name()),
          });
        });
      }
      Err(e) => {
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Failed to open {}: {e}", editor.display_name()),
          });
        });
      }
    }
  }
}
