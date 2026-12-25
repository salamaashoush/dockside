//! Kubernetes `StatefulSet` operations

use gpui_kit::App;

use crate::services::{finish_operation, start_task, with_cluster};
use crate::state::{LoadState, StateChanged, docker_state};

pub fn refresh_statefulsets(cx: &mut App) {
  let state = docker_state(cx);
  let is_initial = matches!(state.read(cx).statefulsets_state, LoadState::NotLoaded);
  if is_initial {
    state.update(cx, |s, _| s.statefulsets_state = LoadState::Loading);
  }
  let selected_ns = state.read(cx).selected_namespace.clone();
  let namespace = if selected_ns == "all" { None } else { Some(selected_ns) };

  let ctx_gen = state.read(cx).kube_context_generation;
  let tokio_task = with_cluster(cx, move |client| async move {
    client.list_statefulsets(namespace.as_deref()).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |s, cx| match result {
        Ok(Ok(items)) => {
          s.statefulsets = items;
          s.statefulsets_state = LoadState::Loaded;
          cx.emit(StateChanged::StatefulSetsUpdated);
        }
        Ok(Err(e)) => s.statefulsets_state = LoadState::Error(e.to_string()),
        Err(e) => s.statefulsets_state = LoadState::Error(e.to_string()),
      });
    });
  })
  .detach();
}

pub fn delete_statefulset(name: String, namespace: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Deleting statefulset '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.delete_statefulset(&name, &namespace).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("StatefulSet '{label}' deleted"),
    format!("Failed to delete statefulset '{label}'"),
    |(), cx| refresh_statefulsets(cx),
  );
}

pub fn scale_statefulset(name: String, namespace: String, replicas: i32, cx: &mut App) {
  let task_id = start_task(cx, format!("Scaling statefulset '{name}' to {replicas}..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.scale_statefulset(&name, &namespace, replicas).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("StatefulSet '{label}' scaled to {replicas}"),
    format!("Failed to scale statefulset '{label}'"),
    |(), cx| refresh_statefulsets(cx),
  );
}

pub fn rollout_restart_statefulset(name: String, namespace: String, cx: &mut App) {
  rollout_restart_kind("StatefulSet", name, namespace, cx);
}

pub fn rollout_restart_kind(kind: &'static str, name: String, namespace: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Restarting {kind} '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.rollout_restart_apps(kind, &name, &namespace).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("{kind} '{label}' restarted"),
    format!("Failed to restart {kind} '{label}'"),
    |(), _| {},
  );
}

pub fn get_statefulset_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  let name_clone = name.clone();
  let namespace_clone = namespace.clone();

  let tokio_task = with_cluster(cx, move |client| async move {
    client.get_statefulset_yaml(&name, &namespace).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    let yaml = match result {
      Ok(y) => y,
      Err(e) => format!("Error: {e}"),
    };

    cx.update(|cx| {
      state.update(cx, |_state, cx| {
        cx.emit(StateChanged::StatefulSetYamlLoaded {
          name: name_clone,
          namespace: namespace_clone,
          yaml,
        });
      });
    });
  })
  .detach();
}

pub fn apply_statefulset_yaml(name: String, namespace: String, yaml: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Applying statefulset '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.apply_statefulset_yaml(&name, &namespace, &yaml).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("StatefulSet '{label}' applied"),
    format!("Failed to apply statefulset '{label}'"),
    |(), cx| refresh_statefulsets(cx),
  );
}
