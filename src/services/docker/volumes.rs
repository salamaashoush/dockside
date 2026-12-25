//! Volume operations

use std::collections::HashMap;

use crate::services::finish_operation;
use gpui_kit::App;

use crate::services::{complete_task, fail_task, start_task, with_docker};
use crate::state::{StateChanged, docker_state};

use super::super::core::{DispatcherEvent, dispatcher};

pub fn create_volume(name: String, driver: String, labels: Vec<(String, String)>, cx: &mut App) {
  let task_id = start_task(cx, format!("Creating volume {name}..."));
  let failure = format!("Failed to create volume {name}");

  let tokio_task = with_docker(cx, move |docker| async move {
    docker.create_volume_with_opts(&name, &driver, labels).await
  });

  finish_operation(cx, task_id, tokio_task, "Volume created", failure, |_, cx| {
    refresh_volumes(cx);
  });
}

pub fn backup_volume(name: String, dest_dir: std::path::PathBuf, cx: &mut App) {
  let task_id = start_task(cx, format!("Backing up volume {name}..."));
  let disp = dispatcher(cx);
  let label = name.clone();

  let tokio_task = with_docker(
    cx,
    move |docker| async move { docker.backup_volume(&name, &dest_dir).await },
  );

  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    cx.update(|cx| match result {
      Ok(Ok(path)) => {
        complete_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Volume '{label}' backed up to {}", path.display()),
          });
        });
      }
      Ok(Err(e)) => {
        fail_task(cx, task_id, e.to_string());
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Backup '{label}' failed: {e}"),
          });
        });
      }
      Err(e) => {
        fail_task(cx, task_id, e.to_string());
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed { error: e.to_string() });
        });
      }
    });
  })
  .detach();
}

pub fn restore_volume(name: String, archive_path: std::path::PathBuf, cx: &mut App) {
  let task_id = start_task(cx, format!("Restoring volume {name}..."));
  let label = name.clone();

  let tokio_task = with_docker(cx, move |docker| async move {
    docker.restore_volume(&name, &archive_path).await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Volume '{label}' restored"),
    format!("Restore '{label}' failed"),
    |(), cx| refresh_volumes(cx),
  );
}

pub fn clone_volume(src: String, dst: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Cloning volume {src} to {dst}..."));
  let failure = format!("Failed to clone volume {src} to {dst}");
  let dst_label = dst.clone();

  let tokio_task = with_docker(cx, move |docker| async move { docker.clone_volume(&src, &dst).await });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Volume cloned to '{dst_label}'"),
    failure,
    |_, cx| refresh_volumes(cx),
  );
}

pub fn delete_volume(name: String, cx: &mut App) {
  let task_id = start_task(cx, "Deleting volume...".to_string());

  let tokio_task = with_docker(cx, move |docker| async move { docker.remove_volume(&name, true).await });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Volume deleted",
    "Failed to delete volume",
    |(), cx| refresh_volumes(cx),
  );
}

pub fn refresh_volumes(cx: &mut App) {
  let mut known: HashMap<_, _> = docker_state(cx)
    .read(cx)
    .volumes
    .iter()
    .filter_map(|volume| Some((volume.name.clone(), volume.usage_data.clone()?)))
    .collect();
  super::refresh_list(
    cx,
    |docker| async move {
      let mut volumes = docker.list_volumes().await?;
      for volume in &mut volumes {
        volume.usage_data = known.remove(&volume.name);
      }
      Ok(volumes)
    },
    |state| (&mut state.volumes, &mut state.volumes_state),
    StateChanged::VolumesUpdated,
  );
  refresh_volume_usage(cx);
}

/// Sizes arrive after the list, because the engine has to measure them.
fn refresh_volume_usage(cx: &mut App) {
  let state = docker_state(cx);
  let usage = with_docker(cx, |docker| async move {
    // Listing again after measuring keeps the two in step.
    let mut usage = docker.volume_usage().await?;
    let mut volumes = docker.list_volumes().await?;
    for volume in &mut volumes {
      volume.usage_data = usage.remove(&volume.name);
    }
    Ok(volumes)
  });
  cx.spawn(async move |cx| {
    if let Ok(Ok(volumes)) = usage.await {
      cx.update(|cx| {
        state.update(cx, |state, cx| {
          state.volumes = volumes;
          cx.emit(StateChanged::VolumesUpdated);
        });
      });
    }
  })
  .detach();
}
