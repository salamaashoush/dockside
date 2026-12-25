//! Kubernetes cluster overview operations: nodes, events, namespace CRUD.

use gpui_kit::App;

use crate::services::{complete_task, fail_task, finish_operation, start_task, with_cluster};
use crate::state::{LoadState, StateChanged, docker_state};
use dockside_core::kubernetes::NodeTaint;

use super::super::core::{DispatcherEvent, dispatcher};

pub fn refresh_nodes(cx: &mut App) {
  let state = docker_state(cx);
  let is_initial = matches!(state.read(cx).nodes_state, LoadState::NotLoaded);
  if is_initial {
    state.update(cx, |s, _| s.nodes_state = LoadState::Loading);
  }
  let ctx_gen = state.read(cx).kube_context_generation;
  let tokio_task = with_cluster(cx, move |client| async move { client.list_nodes().await });
  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |s, cx| match result {
        Ok(Ok(items)) => {
          s.nodes = items;
          s.nodes_state = LoadState::Loaded;
          cx.emit(StateChanged::NodesUpdated);
        }
        Ok(Err(e)) => s.nodes_state = LoadState::Error(e.to_string()),
        Err(e) => s.nodes_state = LoadState::Error(e.to_string()),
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
    let result = tokio_task.await;
    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |s, cx| match result {
        Ok(Ok(items)) => {
          s.events = items;
          s.events_state = LoadState::Loaded;
          cx.emit(StateChanged::EventsUpdated);
        }
        Ok(Err(e)) => s.events_state = LoadState::Error(e.to_string()),
        Err(e) => s.events_state = LoadState::Error(e.to_string()),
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
  let label = name.clone();
  let action = if unschedulable { "Cordoning" } else { "Uncordoning" };
  let task_id = start_task(cx, format!("{action} node '{name}'..."));
  let disp = dispatcher(cx);
  let tokio_task = with_cluster(cx, move |client| async move {
    client.set_node_unschedulable(&name, unschedulable).await
  });
  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| match result {
      Ok(()) => {
        complete_task(cx, task_id);
        let verb = if unschedulable { "cordoned" } else { "uncordoned" };
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Node '{label}' {verb}"),
          });
        });
        refresh_nodes(cx);
      }
      Err(e) => {
        fail_task(cx, task_id, e.to_string());
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Failed to update node '{label}': {e}"),
          });
        });
      }
    });
  })
  .detach();
}

pub fn drain_node(name: String, cx: &mut App) {
  let label = name.clone();
  let task_id = start_task(cx, format!("Draining node '{name}'..."));
  let disp = dispatcher(cx);
  let tokio_task = with_cluster(cx, move |client| async move { client.drain_node(&name).await });
  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| match result {
      Ok(count) => {
        complete_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Node '{label}' drained ({count} pods evicted)"),
          });
        });
        refresh_nodes(cx);
        crate::services::refresh_kind(dockside_core::kubernetes::K8sKind::Pod, cx);
      }
      Err(e) => {
        fail_task(cx, task_id, e.to_string());
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Failed to drain node '{label}': {e}"),
          });
        });
      }
    });
  })
  .detach();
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

/// Fetch a node's YAML and emit `NodeYamlLoaded` for the detail pane.
pub fn get_node_yaml(name: String, cx: &mut App) {
  let state = docker_state(cx);
  let name_for_event = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move { client.get_node_yaml(&name).await });
  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    let yaml = match result {
      Ok(y) => y,
      Err(e) => format!("Error: {e}"),
    };
    cx.update(|cx| {
      state.update(cx, |_s, cx| {
        cx.emit(StateChanged::NodeYamlLoaded {
          name: name_for_event,
          yaml,
        });
      });
    });
  })
  .detach();
}

pub fn apply_node_yaml(name: String, yaml: String, cx: &mut App) {
  let label = name.clone();
  let task_id = start_task(cx, format!("Applying node '{name}'..."));
  let tokio_task = with_cluster(
    cx,
    move |client| async move { client.apply_node_yaml(&name, &yaml).await },
  );
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Node '{label}' applied"),
    format!("Failed to apply node '{label}'"),
    |(), cx| refresh_nodes(cx),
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
