//! Volume operations

use dockside_core::docker::VolumeCreateConfig;
use std::collections::HashMap;

use crate::services::finish_operation;
use gpui_kit::App;

use crate::services::{end_task, start_task, with_docker};
use crate::state::{StateChanged, docker_state};

use super::super::core::{DispatcherEvent, dispatcher};

pub fn create_volume(config: VolumeCreateConfig, cx: &mut App) {
  let name = config.name.clone();
  let task_id = start_task(cx, format!("Creating volume {name}"));
  let (done, failure) = (
    format!("Created volume {name}"),
    format!("Couldn't create volume {name}"),
  );

  let tokio_task = with_docker(cx, move |docker| async move { docker.create_volume(config).await });

  finish_operation(cx, task_id, tokio_task, done, failure, |_, cx| {
    refresh_volumes(cx);
  });
}

pub fn backup_volume(name: String, dest_dir: std::path::PathBuf, cx: &mut App) {
  let task_id = start_task(cx, format!("Backing up volume {name}"));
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
        end_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Volume {label} backed up to {}", path.display()),
          });
        });
      }
      Ok(Err(e)) => {
        end_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Backup {label} failed: {e}"),
          });
        });
      }
      Err(e) => {
        end_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed { error: e.to_string() });
        });
      }
    });
  })
  .detach();
}

pub fn restore_volume(name: String, archive_path: std::path::PathBuf, cx: &mut App) {
  let task_id = start_task(cx, format!("Restoring volume {name}"));
  let label = name.clone();

  let tokio_task = with_docker(cx, move |docker| async move {
    docker.restore_volume(&name, &archive_path).await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Restored volume {label}"),
    format!("Couldn't restore volume {label}"),
    |(), cx| refresh_volumes(cx),
  );
}

pub fn clone_volume(src: String, dst: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Cloning volume {src} to {dst}"));
  let failure = format!("Couldn't clone volume {src} to {dst}");
  let dst_label = dst.clone();

  let tokio_task = with_docker(cx, move |docker| async move { docker.clone_volume(&src, &dst).await });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Cloned the volume to {dst_label}"),
    failure,
    |_, cx| refresh_volumes(cx),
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
