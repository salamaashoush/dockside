//! Keeps lists current: watches the Docker engine, the active cluster and the
//! Colima machines, and refreshes what changed.
//!
//! Each watch is a task held in [`Watchers`]. Replacing the task cancels the
//! old watch, which is how switching engine or cluster redirects it.

mod batch;

use std::time::Duration;

use dockside_core::colima::ColimaClient;
use dockside_core::docker::DockerChange;
use dockside_core::kubernetes::ClusterChange;
use gpui_kit::{App, Global, Task};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinError;

use self::batch::ChangeBatches;
use super::cluster_session::{cluster_pool, current_session};
use super::{Tokio, docker_client};
use crate::services;
use crate::state::settings_state;

const BATCH_WINDOW: Duration = Duration::from_millis(250);
const RETRY: Duration = Duration::from_secs(5);
const MACHINE_POLL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Change {
  Docker(DockerChange),
  /// No engine is connected; one may have started since the last attempt.
  DockerMissing,
  Cluster(ClusterChange),
  Machines,
}

type Watch = Task<Result<(), JoinError>>;

struct Watchers {
  changes: UnboundedSender<Change>,
  docker: Watch,
  cluster: Watch,
  _machines: Watch,
  _refresh: Task<()>,
}

impl Global for Watchers {}

pub fn start_watchers(cx: &mut App) {
  let (changes, mut batches) = ChangeBatches::new(BATCH_WINDOW);
  // The window is a tokio timer, so batching runs there and hands over.
  let (batch_sender, mut ready) = tokio::sync::mpsc::unbounded_channel();
  Tokio::spawn(cx, async move {
    while let Some(batch) = batches.next().await {
      if batch_sender.send(batch).is_err() {
        break;
      }
    }
  })
  .detach();
  let refresh = cx.spawn(async move |cx| {
    while let Some(batch) = ready.recv().await {
      cx.update(|cx| batch.into_iter().for_each(|change| refresh(change, cx)));
    }
  });

  let machines = if settings_state(cx).read(cx).settings.colima_enabled {
    watch_machines(changes.clone(), cx)
  } else {
    Task::ready(Ok(()))
  };
  cx.set_global(Watchers {
    changes,
    docker: Task::ready(Ok(())),
    cluster: Task::ready(Ok(())),
    _machines: machines,
    _refresh: refresh,
  });
  watch_docker(cx);
  watch_cluster(cx);
}

/// Stop every watch.
pub fn stop_watchers(cx: &mut App) {
  if cx.has_global::<Watchers>() {
    cx.remove_global::<Watchers>();
  }
}

/// Watch the connected Docker engine, replacing any earlier watch.
pub fn watch_docker(cx: &mut App) {
  let Some(changes) = cx.try_global::<Watchers>().map(|w| w.changes.clone()) else {
    return;
  };
  let watch = Tokio::spawn(cx, async move {
    let mut missed_events = false;
    loop {
      let client = docker_client().read().await.clone();
      let Some(client) = client else {
        // The first connection is usually still being made at launch.
        tokio::time::sleep(RETRY).await;
        if docker_client().read().await.is_none() {
          changes.send(Change::DockerMissing).ok();
        }
        continue;
      };
      if missed_events && client.ping().await {
        for change in DockerChange::ALL {
          changes.send(Change::Docker(change)).ok();
        }
      }
      if let Err(err) = client
        .watch(|change| {
          changes.send(Change::Docker(change)).ok();
        })
        .await
      {
        tracing::debug!("Docker watch: {err:#}");
      }
      missed_events = true;
      tokio::time::sleep(RETRY).await;
    }
  });
  cx.global_mut::<Watchers>().docker = watch;
}

/// Watch the active cluster, replacing any earlier watch.
pub fn watch_cluster(cx: &mut App) {
  let Some(changes) = cx.try_global::<Watchers>().map(|w| w.changes.clone()) else {
    return;
  };
  let watch = if settings_state(cx).read(cx).settings.kubernetes_enabled {
    let session = current_session(cx);
    let pool = cluster_pool(cx);
    Tokio::spawn(cx, async move {
      loop {
        match pool.client(&session).await {
          Ok(client) => {
            client
              .watch(|change| {
                changes.send(Change::Cluster(change)).ok();
              })
              .await;
          }
          Err(err) => tracing::debug!("cluster watch: {err:#}"),
        }
        tokio::time::sleep(RETRY).await;
      }
    })
  } else {
    Task::ready(Ok(()))
  };
  cx.global_mut::<Watchers>().cluster = watch;
}

/// Colima has no event stream, so its machines are polled.
fn watch_machines(changes: UnboundedSender<Change>, cx: &mut App) -> Watch {
  Tokio::spawn(cx, async move {
    let mut known = None;
    loop {
      // `colima list` is a blocking child process.
      if let Ok(Ok(machines)) = tokio::task::spawn_blocking(ColimaClient::list_briefly).await {
        let mut current: Vec<_> = machines.into_iter().map(|m| (m.name, m.status)).collect();
        current.sort_by(|a, b| a.0.cmp(&b.0));
        if known.as_ref().is_some_and(|known| *known != current) {
          changes.send(Change::Machines).ok();
        }
        known = Some(current);
      }
      tokio::time::sleep(MACHINE_POLL).await;
    }
  })
}

fn refresh(change: Change, cx: &mut App) {
  match change {
    Change::Docker(DockerChange::Containers) => services::refresh_containers(cx),
    Change::Docker(DockerChange::Images) => services::refresh_images(cx),
    Change::Docker(DockerChange::Volumes) => services::refresh_volumes(cx),
    Change::Docker(DockerChange::Networks) => services::refresh_networks(cx),
    Change::DockerMissing => services::load_initial_data(cx),
    Change::Cluster(ClusterChange::Objects(kind)) => services::refresh_kind(kind, cx),
    Change::Cluster(ClusterChange::Nodes) => services::refresh_nodes(cx),
    Change::Cluster(ClusterChange::Namespaces) => services::refresh_namespaces(cx),
    Change::Machines => services::refresh_machines(cx),
  }
}
