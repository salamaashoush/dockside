//! Deletes any number of things as one operation: one line of progress, one
//! message about how it went.

use std::collections::HashSet;

use dockside_core::kubernetes::{
  ConfigMapInfo, CronJobInfo, DaemonSetInfo, DeploymentInfo, IngressInfo, JobInfo, K8sKind, PodInfo, PvcInfo,
  SecretInfo, ServiceInfo, StatefulSetInfo,
};
use dockside_core::models::RunnerKind;
use gpui_kit::{App, Task};

use super::{
  Tokio, ask_docker, end_task, model_runner, refresh_builds, refresh_containers, refresh_disk_usage, refresh_images,
  refresh_kind, refresh_models, refresh_networks, refresh_volumes, report_failure, report_success, set_task_progress,
  start_task, with_cluster,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
  Container {
    id: String,
    /// Even if it runs.
    force: bool,
  },
  Image(String),
  Build(String),
  Volume(String),
  Network(String),
  BuildCache,
  Model(RunnerKind, String),
  Object {
    kind: K8sKind,
    name: String,
    namespace: String,
  },
}

fn remove_object(kind: K8sKind, name: String, namespace: String, cx: &mut App) -> Task<anyhow::Result<()>> {
  macro_rules! delete {
    ($info:ty) => {
      with_cluster(cx, move |client| async move {
        client.delete_object::<$info>(&name, &namespace).await
      })
    };
  }
  let work = match kind {
    K8sKind::Pod => delete!(PodInfo),
    K8sKind::Deployment => delete!(DeploymentInfo),
    K8sKind::StatefulSet => delete!(StatefulSetInfo),
    K8sKind::DaemonSet => delete!(DaemonSetInfo),
    K8sKind::Job => delete!(JobInfo),
    K8sKind::CronJob => delete!(CronJobInfo),
    K8sKind::Service => delete!(ServiceInfo),
    K8sKind::Ingress => delete!(IngressInfo),
    K8sKind::Pvc => delete!(PvcInfo),
    K8sKind::Secret => delete!(SecretInfo),
    K8sKind::ConfigMap => delete!(ConfigMapInfo),
  };
  cx.spawn(async move |_| work.await?)
}

impl Removal {
  fn start(self, cx: &mut App) -> Task<anyhow::Result<()>> {
    match self {
      Self::Container { id, force } => {
        ask_docker(
          cx,
          move |docker| async move { docker.remove_container(&id, force).await },
        )
      }
      Self::Image(id) => ask_docker(cx, move |docker| async move { docker.remove_image(&id, true).await }),
      Self::Build(id) => ask_docker(cx, move |docker| async move { docker.remove_build(&id).await }),
      Self::Volume(name) => ask_docker(cx, move |docker| async move { docker.remove_volume(&name, true).await }),
      Self::Network(id) => ask_docker(cx, move |docker| async move { docker.remove_network(&id).await }),
      Self::BuildCache => ask_docker(cx, |docker| async move { docker.clear_build_cache().await }),
      Self::Model(kind, name) => {
        let Some(runner) = model_runner(kind, cx) else {
          return Task::ready(Err(anyhow::anyhow!("its engine is gone")));
        };
        let work = Tokio::spawn(cx, async move { runner.delete(&name).await });
        cx.spawn(async move |_| work.await?)
      }
      Self::Object { kind, name, namespace } => remove_object(kind, name, namespace, cx),
    }
  }

  /// Bring the list this was in up to date.
  fn refresh(&self, cx: &mut App) {
    match self {
      Self::Container { .. } => refresh_containers(cx),
      Self::Image(_) => refresh_images(cx),
      Self::Build(_) => refresh_builds(cx),
      Self::Volume(_) => refresh_volumes(cx),
      Self::Network(_) => refresh_networks(cx),
      Self::BuildCache => {}
      Self::Model(..) => refresh_models(cx),
      Self::Object { kind, .. } => refresh_kind(*kind, cx),
    }
  }
}

/// How it went, and whether all of it did. `only` names the one thing that was
/// to be deleted, if it was one.
fn summarize(only: Option<&str>, total: usize, many: &str, failures: &[String]) -> Result<String, String> {
  if let Some(name) = only {
    return match failures.first() {
      None => Ok(format!("Deleted {name}")),
      Some(failure) => Err(format!("Couldn't delete {failure}")),
    };
  }
  if failures.is_empty() {
    return Ok(format!("Deleted {total} {many}"));
  }
  let deleted = total - failures.len();
  Err(format!("Deleted {deleted} of {total} {many}\n{}", failures.join("\n")))
}

/// Delete all of `items`, each given with its name, carrying on past those
/// that can't be. `many` is what they are called, such as `volumes`.
pub fn remove_all(many: &'static str, items: Vec<(String, Removal)>, cx: &mut App) {
  let total = items.len();
  let only = (total == 1).then(|| items[0].0.clone());
  let task = start_task(
    cx,
    match &only {
      Some(name) => format!("Deleting {name}"),
      None => format!("Deleting {total} {many}"),
    },
  );
  cx.spawn(async move |cx| {
    let mut failures = Vec::new();
    let mut touched = Vec::new();
    let mut kinds = HashSet::new();
    for (done, (name, removal)) in items.into_iter().enumerate() {
      let work = cx.update(|cx| {
        #[allow(clippy::cast_precision_loss, reason = "drawn as a bar")]
        let progress = done as f32 / total as f32;
        if total > 1 {
          set_task_progress(cx, task, Some(progress), name.clone());
        }
        removal.clone().start(cx)
      });
      if let Err(err) = work.await {
        failures.push(format!("{name}: {err:#}"));
      }
      let object = match &removal {
        Removal::Object { kind, .. } => Some(*kind),
        _ => None,
      };
      if kinds.insert((std::mem::discriminant(&removal), object)) {
        touched.push(removal);
      }
    }
    cx.update(|cx| {
      end_task(cx, task);
      match summarize(only.as_deref(), total, many, &failures) {
        Ok(message) => report_success(message, cx),
        Err(message) => report_failure(message, cx),
      }
      for removal in touched {
        removal.refresh(cx);
      }
      refresh_disk_usage(cx);
    });
  })
  .detach();
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn what_could_not_be_deleted_is_named() {
    assert_eq!(summarize(None, 3, "volumes", &[]), Ok("Deleted 3 volumes".into()));
    let failures = ["data: in use".to_string()];
    assert_eq!(
      summarize(None, 3, "volumes", &failures),
      Err("Deleted 2 of 3 volumes\ndata: in use".into())
    );
    assert_eq!(summarize(Some("data"), 1, "volumes", &[]), Ok("Deleted data".into()));
    assert_eq!(
      summarize(Some("data"), 1, "volumes", &failures),
      Err("Couldn't delete data: in use".into())
    );
  }
}
