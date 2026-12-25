//! Kubernetes `DaemonSet` operations

use gpui_kit::App;

use crate::services::{finish_operation, start_task, with_cluster};
use crate::state::{LoadState, StateChanged, docker_state};

pub fn refresh_daemonsets(cx: &mut App) {
  let state = docker_state(cx);
  let is_initial = matches!(state.read(cx).daemonsets_state, LoadState::NotLoaded);
  if is_initial {
    state.update(cx, |s, _| s.daemonsets_state = LoadState::Loading);
  }
  let selected_ns = state.read(cx).selected_namespace.clone();
  let namespace = if selected_ns == "all" { None } else { Some(selected_ns) };

  let ctx_gen = state.read(cx).kube_context_generation;
  let tokio_task = with_cluster(cx, move |client| async move {
    client.list_daemonsets(namespace.as_deref()).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |s, cx| match result {
        Ok(Ok(items)) => {
          s.daemonsets = items;
          s.daemonsets_state = LoadState::Loaded;
          cx.emit(StateChanged::DaemonSetsUpdated);
        }
        Ok(Err(e)) => s.daemonsets_state = LoadState::Error(e.to_string()),
        Err(e) => s.daemonsets_state = LoadState::Error(e.to_string()),
      });
    });
  })
  .detach();
}

pub fn delete_daemonset(name: String, namespace: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Deleting daemonset '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.delete_daemonset(&name, &namespace).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("DaemonSet '{label}' deleted"),
    format!("Failed to delete daemonset '{label}'"),
    |(), cx| refresh_daemonsets(cx),
  );
}

pub fn rollout_restart_daemonset(name: String, namespace: String, cx: &mut App) {
  super::statefulsets::rollout_restart_kind("DaemonSet", name, namespace, cx);
}

pub fn get_daemonset_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  let name_clone = name.clone();
  let namespace_clone = namespace.clone();

  let tokio_task = with_cluster(cx, move |client| async move {
    client.get_daemonset_yaml(&name, &namespace).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    let yaml = match result {
      Ok(y) => y,
      Err(e) => format!("Error: {e}"),
    };

    cx.update(|cx| {
      state.update(cx, |_state, cx| {
        cx.emit(StateChanged::DaemonSetYamlLoaded {
          name: name_clone,
          namespace: namespace_clone,
          yaml,
        });
      });
    });
  })
  .detach();
}

pub fn apply_daemonset_yaml(name: String, namespace: String, yaml: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Applying daemonset '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.apply_daemonset_yaml(&name, &namespace, &yaml).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("DaemonSet '{label}' applied"),
    format!("Failed to apply daemonset '{label}'"),
    |(), cx| refresh_daemonsets(cx),
  );
}
