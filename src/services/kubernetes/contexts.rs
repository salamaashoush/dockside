//! Kubeconfig context discovery + switching.
//!
//! The active context is persisted to `settings.kube_context`. Switching wipes per-cluster state and bumps a generation guard
//! so a slow in-flight request from the previous context can't repaint.

use std::path::PathBuf;

use gpui_kit::{App, Task};
use tokio::task::JoinError;

use crate::services::{Tokio, cluster_pool, custom_kubeconfig};
use crate::state::{ClusterCheck, SettingsChanged, StateChanged, docker_state, settings_state};
use dockside_core::kubernetes::{ClusterSession, K8sKind, KubeClient, Kubeconfigs, NewCluster};

use super::super::core::{DispatcherEvent, dispatcher};

fn toast_ok(cx: &mut App, message: String) {
  dispatcher(cx).update(cx, |_, cx| {
    cx.emit(DispatcherEvent::TaskCompleted { message });
  });
}

fn toast_err(cx: &mut App, error: String) {
  dispatcher(cx).update(cx, |_, cx| {
    cx.emit(DispatcherEvent::TaskFailed { error });
  });
}

/// Run `edit` on the kubeconfig files, then reconnect with what they now say.
fn edit_kubeconfig<R: Send + 'static>(
  cx: &mut App,
  edit: impl FnOnce(Kubeconfigs) -> anyhow::Result<R> + Send + 'static,
) -> Task<Result<anyhow::Result<R>, JoinError>> {
  let kubeconfig = custom_kubeconfig(cx);
  let pool = cluster_pool(cx);
  Tokio::spawn(cx, async move {
    let result = edit(Kubeconfigs::discover(kubeconfig.as_deref()));
    pool.clear().await;
    result
  })
}

/// Startup hook: restore the persisted active context and parse the
/// kubeconfig so the switcher is populated from launch. No-op when the
/// Kubernetes feature is disabled.
pub fn bootstrap_kube_contexts(cx: &mut App) {
  let settings = settings_state(cx).read(cx).settings.clone();
  if !settings.kubernetes_enabled {
    return;
  }
  if !settings.kube_context.is_empty() {
    docker_state(cx).update(cx, |s, _cx| {
      s.set_active_kube_context(Some(settings.kube_context.clone()));
    });
  }
  refresh_kube_contexts(cx);
}

/// Reload the kubeconfig context list (sync parse, no API connection).
pub fn refresh_kube_contexts(cx: &mut App) {
  if crate::services::is_demo() {
    return;
  }
  let state = docker_state(cx);
  let first_load = state.read(cx).active_kube_context.is_none();
  let tokio_task = {
    let kubeconfig = custom_kubeconfig(cx);
    Tokio::spawn(cx, async move {
      dockside_core::kubernetes::list_kube_contexts(kubeconfig.as_deref())
    })
  };
  cx.spawn(async move |cx| {
    let contexts = tokio_task.await.unwrap_or_default();
    cx.update(|cx| {
      state.update(cx, |s, cx| {
        s.set_kube_contexts(contexts);
        // Stay on this cluster even if `kubectl config use-context` later
        // changes the default underneath us.
        let active = s.current_kube_context_name();
        s.set_active_kube_context(active);
        cx.emit(StateChanged::KubeContextsUpdated);
      });
      if first_load {
        super::super::watch_cluster(cx);
      }
    });
  })
  .detach();
}

/// The kubeconfig may have changed, and with it where clusters are.
pub fn reload_clusters(cx: &mut App) {
  let settings = &settings_state(cx).read(cx).settings;
  if !settings.kubernetes_enabled {
    return;
  }
  let dropped = edit_kubeconfig(cx, |_| Ok(()));
  cx.spawn(async move |cx| {
    dropped.await.ok();
    cx.update(|cx| {
      refresh_kube_contexts(cx);
      super::super::watch_cluster(cx);
    });
  })
  .detach();
}

/// Switch the active kubeconfig context: persist it, clear all k8s state,
/// bump the generation guard, then fan out a full reload across every
/// k8s view. No-op if `name` is already active.
pub fn set_kube_context(name: String, cx: &mut App) {
  let state = docker_state(cx);
  if state.read(cx).current_kube_context_name().as_deref() == Some(name.as_str()) {
    return;
  }

  settings_state(cx).update(cx, |s, cx| {
    s.settings.kube_context.clone_from(&name);
    s.settings.kube_namespace.clear();
    if let Err(e) = s.settings.save() {
      tracing::warn!("Failed to persist kube_context: {e}");
    }
    cx.emit(SettingsChanged::SettingsUpdated);
  });

  let label = name.clone();
  state.update(cx, |s, cx| {
    s.set_active_kube_context(Some(name));
    s.set_selected_namespace("all".into());
    s.clear_k8s_data();
    s.bump_kube_generation();
    cx.emit(StateChanged::KubeContextSwitched);
    for kind in K8sKind::ALL {
      cx.emit(StateChanged::ObjectsUpdated(kind));
    }
    cx.emit(StateChanged::NamespacesUpdated);
    cx.emit(StateChanged::NodesUpdated);
  });

  dispatcher(cx).update(cx, |_, cx| {
    cx.emit(DispatcherEvent::TaskCompleted {
      message: format!("Switched to context '{label}'"),
    });
  });

  // Re-parse contexts (updates the current-context marker), then refetch
  // every resource under the new context.
  refresh_kube_contexts(cx);
  super::refresh_namespaces(cx);
  super::refresh_all_kinds(cx);
  super::super::watch_cluster(cx);
  super::cluster::refresh_nodes(cx);
  super::cluster::refresh_events(cx);
  super::cluster::refresh_node_metrics(cx);
}

// ============================================================================
// Cluster CRUD (kubeconfig editor) — all writes go through Kubeconfigs,
// which edits per-origin file atomically with a one-time .dockside.bak.
// ============================================================================

/// Add a manually-described cluster to the primary kubeconfig.
pub fn add_cluster(spec: NewCluster, cx: &mut App) {
  let name = spec.context_name.clone();
  let task = edit_kubeconfig(cx, move |kubeconfigs| kubeconfigs.add(&spec));
  cx.spawn(async move |cx| {
    let result = task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| match result {
      Ok(()) => {
        toast_ok(cx, format!("Cluster '{name}' added"));
        refresh_kube_contexts(cx);
      }
      Err(e) => toast_err(cx, format!("Failed to add cluster: {e}")),
    });
  })
  .detach();
}

/// Merge an external kubeconfig file into the primary kubeconfig.
pub fn import_kubeconfig_file(path: PathBuf, cx: &mut App) {
  let shown = path.display().to_string();
  let task = edit_kubeconfig(cx, move |kubeconfigs| kubeconfigs.import_file(&path));
  cx.spawn(async move |cx| {
    let result = task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| match result {
      Ok(contexts) => {
        toast_ok(cx, format!("Imported {} from {shown}", contexts.join(", ")));
        refresh_kube_contexts(cx);
      }
      Err(e) => toast_err(cx, format!("Import failed: {e}")),
    });
  })
  .detach();
}

/// Delete a context. If it was the app's active context, fall back to the
/// kubeconfig default on next client build.
pub fn remove_kube_context(name: String, cx: &mut App) {
  let was_active = docker_state(cx).read(cx).current_kube_context_name().as_deref() == Some(name.as_str());
  let label = name.clone();
  let task = edit_kubeconfig(cx, move |kubeconfigs| kubeconfigs.remove_context(&name));
  cx.spawn(async move |cx| {
    let result = task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| match result {
      Ok(()) => {
        if was_active {
          settings_state(cx).update(cx, |s, cx| {
            s.settings.kube_context.clear();
            let _ = s.settings.save();
            cx.emit(SettingsChanged::SettingsUpdated);
          });
          docker_state(cx).update(cx, |s, _| s.set_active_kube_context(None));
        }
        toast_ok(cx, format!("Context '{label}' removed"));
        refresh_kube_contexts(cx);
      }
      Err(e) => toast_err(cx, format!("Failed to remove context: {e}")),
    });
  })
  .detach();
}

/// Rename a context and/or change its default namespace.
pub fn edit_kube_context(old_name: String, new_name: String, namespace: String, cx: &mut App) {
  let was_active = docker_state(cx).read(cx).current_kube_context_name().as_deref() == Some(old_name.as_str());
  let old_for_call = old_name.clone();
  let new_for_call = new_name.clone();
  let ns_for_call = namespace;
  let task = edit_kubeconfig(cx, move |kubeconfigs| {
    kubeconfigs.edit_context(&old_for_call, &new_for_call, Some(&ns_for_call), None, None)
  });
  cx.spawn(async move |cx| {
    let result = task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| match result {
      Ok(()) => {
        if was_active && old_name != new_name {
          let nn = new_name.clone();
          settings_state(cx).update(cx, |s, cx| {
            s.settings.kube_context.clone_from(&nn);
            let _ = s.settings.save();
            cx.emit(SettingsChanged::SettingsUpdated);
          });
          docker_state(cx).update(cx, |s, _| s.set_active_kube_context(Some(nn)));
        }
        toast_ok(cx, format!("Context '{old_name}' updated"));
        refresh_kube_contexts(cx);
      }
      Err(e) => toast_err(cx, format!("Failed to edit context: {e}")),
    });
  })
  .detach();
}

/// Make a context the kubeconfig `current-context` *and* the app's active
/// context (full reload), so it behaves like `kubectl config use-context`.
pub fn set_current_kube_context(name: String, cx: &mut App) {
  let for_write = name.clone();
  let task = edit_kubeconfig(cx, move |kubeconfigs| kubeconfigs.set_current(&for_write));
  cx.spawn(async move |cx| {
    let result = task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| match result {
      Ok(()) => set_kube_context(name.clone(), cx),
      Err(e) => toast_err(cx, format!("Failed to set current context: {e}")),
    });
  })
  .detach();
}

fn set_check(name: &str, check: ClusterCheck, cx: &mut App) {
  docker_state(cx).update(cx, |state, cx| {
    state.cluster_checks.insert(name.to_string(), check);
    cx.emit(StateChanged::KubeContextsUpdated);
  });
}

/// Connect to a cluster without switching to it, and remember how it went.
pub fn test_kube_connection(name: String, cx: &mut App) {
  set_check(&name, ClusterCheck::Running, cx);
  let session = ClusterSession {
    kubeconfig: custom_kubeconfig(cx),
    context: Some(name.clone()),
  };
  let version = Tokio::spawn(cx, async move {
    KubeClient::connect_to(&session).await?.server_version().await
  });
  cx.spawn(async move |cx| {
    let check = match version.await.unwrap_or_else(|e| Err(e.into())) {
      Ok(version) => ClusterCheck::Reachable(version),
      Err(err) => ClusterCheck::Failed(format!("{err:#}")),
    };
    cx.update(|cx| set_check(&name, check, cx));
  })
  .detach();
}
