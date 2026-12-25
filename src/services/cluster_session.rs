//! Runs Kubernetes work against the cluster shown in the UI.

use std::path::PathBuf;

use dockside_core::kubernetes::{ClusterPool, ClusterSession, KubeClient};
use gpui_kit::{App, Global, Task};
use tokio::task::JoinError;

use crate::services::Tokio;
use crate::state::{docker_state, settings_state};

#[derive(Default)]
struct GlobalClusterPool(ClusterPool);

impl Global for GlobalClusterPool {}

pub fn cluster_pool(cx: &mut App) -> ClusterPool {
  cx.default_global::<GlobalClusterPool>().0.clone()
}

/// The kubeconfig override from Settings, if any.
pub fn custom_kubeconfig(cx: &App) -> Option<PathBuf> {
  let path = settings_state(cx).read(cx).settings.kubeconfig_path.trim().to_string();
  (!path.is_empty()).then(|| path.into())
}

/// The cluster the user is looking at now.
pub fn current_session(cx: &App) -> ClusterSession {
  let saved = &settings_state(cx).read(cx).settings.kube_context;
  ClusterSession {
    kubeconfig: custom_kubeconfig(cx),
    context: docker_state(cx)
      .read(cx)
      .current_kube_context_name()
      .or_else(|| (!saved.is_empty()).then(|| saved.clone())),
  }
}

/// Run `work` against the current cluster. The cluster is fixed here, before
/// anything runs, so switching context cannot redirect it.
pub fn with_cluster<F, Fut, R>(cx: &mut App, work: F) -> Task<Result<anyhow::Result<R>, JoinError>>
where
  F: FnOnce(KubeClient) -> Fut + Send + 'static,
  Fut: Future<Output = anyhow::Result<R>> + Send,
  R: Send + 'static,
{
  let session = current_session(cx);
  let pool = cluster_pool(cx);
  let demo = super::is_demo();
  Tokio::spawn(cx, async move {
    if demo {
      std::future::pending::<()>().await;
    }
    let result = work(pool.client(&session).await?).await;
    if result.is_err() {
      // The failure may be a stale address or expired credentials.
      pool.forget(&session).await;
    }
    result
  })
}
