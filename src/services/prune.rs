//! Removes unused Docker resources and selected Kubernetes objects.

use dockside_core::docker::PruneResult;
use dockside_core::kubernetes::ClusterPrune;
use gpui_kit::{App, Entity, Task};
use tokio::task::JoinError;

use super::core::{DispatcherEvent, dispatcher};
use super::{
  complete_task, fail_task, refresh_containers, refresh_images, refresh_networks, refresh_volumes, start_task,
  with_cluster, with_docker,
};
use crate::state::docker_state;
use crate::ui::{PruneOptions, PruneView};

/// Carry out `options`. Docker and the cluster are independent: neither needs
/// the other to be reachable.
pub fn prune(view: Entity<PruneView>, options: &PruneOptions, cx: &mut App) {
  let task_id = start_task(cx, "Pruning…");
  view.update(cx, |view, cx| {
    view.set_loading(true);
    cx.notify();
  });

  let docker = options.wants_docker().then(|| prune_docker(options, cx));
  let cluster_prune = ClusterPrune {
    namespace: selected_namespace(cx),
    finished_pods: options.prune_k8s_pods,
    all_pods: options.prune_k8s_pods && options.prune_k8s_pods_all,
    deployments: options.prune_k8s_deployments,
    services: options.prune_k8s_services,
  };
  let cluster = options
    .wants_kubernetes()
    .then(|| with_cluster(cx, move |client| async move { Ok(client.prune(&cluster_prune).await) }));

  cx.spawn(async move |cx| {
    let mut result = PruneResult::default();
    if let Some(docker) = docker {
      match docker.await.unwrap_or_else(|e| Err(e.into())) {
        Ok(pruned) => result = pruned,
        Err(err) => result.failures.push(format!("Docker: {err:#}")),
      }
    }
    if let Some(cluster) = cluster {
      match cluster.await.unwrap_or_else(|e| Err(e.into())) {
        Ok(pruned) => {
          result.pods_deleted = pruned.pods;
          result.deployments_deleted = pruned.deployments;
          result.services_deleted = pruned.services;
          result.failures.extend(pruned.failures);
        }
        Err(err) => result.failures.push(format!("Kubernetes: {err:#}")),
      }
    }

    cx.update(|cx| {
      let event = if result.failures.is_empty() {
        complete_task(cx, task_id);
        DispatcherEvent::TaskCompleted {
          message: result.summary(),
        }
      } else {
        let error = result.failures.join("\n");
        fail_task(cx, task_id, error.clone());
        DispatcherEvent::TaskFailed {
          error: format!("Some resources couldn't be pruned:\n{error}"),
        }
      };
      dispatcher(cx).update(cx, |_, cx| cx.emit(event));
      view.update(cx, |view, cx| {
        view.set_result(result);
        cx.notify();
      });
      refresh_containers(cx);
      refresh_images(cx);
      refresh_volumes(cx);
      refresh_networks(cx);
      crate::services::refresh_kind(dockside_core::kubernetes::K8sKind::Pod, cx);
      crate::services::refresh_kind(dockside_core::kubernetes::K8sKind::Service, cx);
      crate::services::refresh_kind(dockside_core::kubernetes::K8sKind::Deployment, cx);
    });
  })
  .detach();
}

/// The namespace shown in the UI, or `None` for all of them.
pub fn selected_namespace(cx: &App) -> Option<String> {
  let namespace = &docker_state(cx).read(cx).selected_namespace;
  (namespace != "all").then(|| namespace.clone())
}

fn prune_docker(options: &PruneOptions, cx: &mut App) -> Task<Result<anyhow::Result<PruneResult>, JoinError>> {
  let options = options.clone();
  with_docker(cx, move |docker| async move {
    let mut result = PruneResult::default();
    if options.prune_containers {
      result.merge("containers", docker.prune_containers().await);
    }
    if options.prune_images {
      result.merge("images", docker.prune_images(options.images_dangling_only).await);
    }
    if options.prune_volumes {
      result.merge("volumes", docker.prune_volumes().await);
    }
    if options.prune_networks {
      result.merge("networks", docker.prune_networks().await);
    }
    if options.prune_build_cache {
      result.merge("build cache", docker.prune_build_cache(options.build_cache_all).await);
    }
    Ok(result)
  })
}
