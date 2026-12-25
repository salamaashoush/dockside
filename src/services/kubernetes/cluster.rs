//! Kubernetes cluster overview operations: nodes, events, namespace CRUD.

use gpui_kit::{App, Task};

use crate::services::{finish_operation, finish_operation_with, start_task, with_cluster};
use crate::state::{LoadState, StateChanged, docker_state};
use dockside_core::kubernetes::NodeTaint;

pub fn refresh_nodes(cx: &mut App) {
  let state = docker_state(cx);
  let is_initial = matches!(state.read(cx).nodes_state, LoadState::NotLoaded);
  if is_initial {
    state.update(cx, |s, _| s.nodes_state = LoadState::Loading);
  }
  let ctx_gen = state.read(cx).kube_context_generation;
  let tokio_task = with_cluster(cx, move |client| async move { client.list_nodes().await });
  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(e.into()));
    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |s, cx| match result {
        Ok(items) => {
          s.nodes = items;
          s.nodes_state = LoadState::Loaded;
          cx.emit(StateChanged::NodesUpdated);
        }
        Err(e) => {
          s.nodes_state = LoadState::Error(format!("{e:#}"));
          cx.emit(StateChanged::NodesUpdated);
        }
      });
    });
  })
  .detach();
}

/// Probe metrics-server and refresh per-node CPU/memory. `Err` (no
/// metrics.k8s.io) hides the Node Metrics tab; `Ok` shows it.
pub fn refresh_node_metrics(cx: &mut App) {
  let state = docker_state(cx);
  let ctx_gen = state.read(cx).kube_context_generation;
  let tokio_task = with_cluster(cx, move |client| async move { client.node_metrics().await });
  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |s, cx| {
        match result {
          Ok(items) => s.set_node_metrics(items),
          Err(_) => s.clear_node_metrics(),
        }
        cx.emit(StateChanged::NodeMetricsUpdated);
      });
    });
  })
  .detach();
}

pub fn refresh_events(cx: &mut App) {
  let state = docker_state(cx);
  let is_initial = matches!(state.read(cx).events_state, LoadState::NotLoaded);
  if is_initial {
    state.update(cx, |s, _| s.events_state = LoadState::Loading);
  }
  let selected_ns = state.read(cx).selected_namespace.clone();
  let namespace = if selected_ns == "all" { None } else { Some(selected_ns) };

  let ctx_gen = state.read(cx).kube_context_generation;
  let tokio_task = with_cluster(cx, move |client| async move {
    client.list_events(namespace.as_deref()).await
  });
  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(e.into()));
    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |s, cx| match result {
        Ok(items) => {
          s.events = items;
          s.events_state = LoadState::Loaded;
          cx.emit(StateChanged::EventsUpdated);
        }
        Err(e) => {
          s.events_state = LoadState::Error(format!("{e:#}"));
          cx.emit(StateChanged::EventsUpdated);
        }
      });
    });
  })
  .detach();
}

pub fn create_namespace(name: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Creating namespace '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move { client.create_namespace(&name).await });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Namespace '{label}' created"),
    format!("Failed to create namespace '{label}'"),
    |(), cx| super::refresh_namespaces(cx),
  );
}

pub fn cordon_node(name: String, cx: &mut App) {
  set_node_unschedulable(name, true, cx);
}

pub fn uncordon_node(name: String, cx: &mut App) {
  set_node_unschedulable(name, false, cx);
}

fn set_node_unschedulable(name: String, unschedulable: bool, cx: &mut App) {
  let (doing, done) = if unschedulable {
    ("Cordoning", "Cordoned")
  } else {
    ("Uncordoning", "Uncordoned")
  };
  let task_id = start_task(cx, format!("{doing} {name}..."));
  let (done, failed) = (format!("{done} {name}"), format!("Failed to update {name}"));
  let work = with_cluster(cx, move |client| async move {
    client.set_node_unschedulable(&name, unschedulable).await
  });
  finish_operation(cx, task_id, work, done, failed, |(), cx| refresh_nodes(cx));
}

pub fn drain_node(name: &str, cx: &mut App) {
  let task_id = start_task(cx, format!("Draining {name}..."));
  let node = name.to_string();
  let work = with_cluster(cx, move |client| async move {
    let outcome = client.drain_node(&node).await?;
    // The node isn't empty, so don't say that it was drained.
    match outcome.remaining() {
      Some(remaining) => anyhow::bail!("{} pods evicted, but {remaining}", outcome.evicted),
      None => Ok(()),
    }
  });
  finish_operation_with(
    cx,
    task_id,
    work,
    format!("Drained {name}"),
    format!("{name} still has pods"),
    |_, cx| {
      refresh_nodes(cx);
      crate::services::refresh_kind(dockside_core::kubernetes::K8sKind::Pod, cx);
    },
  );
}

pub fn delete_namespace(name: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Deleting namespace '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move { client.delete_namespace(&name).await });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Namespace '{label}' delete requested"),
    format!("Failed to delete namespace '{label}'"),
    |(), cx| super::refresh_namespaces(cx),
  );
}

// ============================================================================
// Node detail: YAML get/apply, label + taint editing
// ============================================================================

pub fn node_yaml(name: String, cx: &mut App) -> Task<anyhow::Result<String>> {
  let work = with_cluster(cx, move |client| async move { client.get_node_yaml(&name).await });
  cx.spawn(async move |_| work.await.unwrap_or_else(|e| Err(e.into())))
}

pub fn apply_node_yaml(name: &str, yaml: String, on_finish: impl FnOnce(bool, &mut App) + 'static, cx: &mut App) {
  let task_id = start_task(cx, format!("Applying {name}..."));
  let node = name.to_string();
  let work = with_cluster(
    cx,
    move |client| async move { client.apply_node_yaml(&node, &yaml).await },
  );
  finish_operation_with(
    cx,
    task_id,
    work,
    format!("Applied {name}"),
    format!("Couldn't apply {name}"),
    |applied, cx| {
      refresh_nodes(cx);
      on_finish(applied.is_some(), cx);
    },
  );
}

/// Upsert `set` labels and delete `removed` keys on a node.
pub fn set_node_labels(name: String, set: Vec<(String, String)>, removed: Vec<String>, cx: &mut App) {
  let label = name.clone();
  let task_id = start_task(cx, format!("Updating labels on '{name}'..."));
  let tokio_task = with_cluster(cx, move |client| async move {
    client.patch_node_labels(&name, &set, &removed).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Labels updated on '{label}'"),
    format!("Failed to update labels on '{label}'"),
    |(), cx| refresh_nodes(cx),
  );
}

/// Replace the node's whole taint set.
pub fn set_node_taints(name: String, taints: Vec<NodeTaint>, cx: &mut App) {
  let label = name.clone();
  let task_id = start_task(cx, format!("Updating taints on '{name}'..."));
  let tokio_task = with_cluster(
    cx,
    move |client| async move { client.set_node_taints(&name, &taints).await },
  );
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Taints updated on '{label}'"),
    format!("Failed to update taints on '{label}'"),
    |(), cx| refresh_nodes(cx),
  );
}
