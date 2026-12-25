//! Kubernetes `Ingress` operations

use gpui_kit::App;

use crate::services::{finish_operation, start_task, with_cluster};
use crate::state::{LoadState, StateChanged, docker_state};

pub fn refresh_ingresses(cx: &mut App) {
  let state = docker_state(cx);
  let is_initial = matches!(state.read(cx).ingresses_state, LoadState::NotLoaded);
  if is_initial {
    state.update(cx, |s, _| s.ingresses_state = LoadState::Loading);
  }
  let selected_ns = state.read(cx).selected_namespace.clone();
  let namespace = if selected_ns == "all" { None } else { Some(selected_ns) };

  let ctx_gen = state.read(cx).kube_context_generation;
  let tokio_task = with_cluster(cx, move |client| async move {
    client.list_ingresses(namespace.as_deref()).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |s, cx| match result {
        Ok(Ok(items)) => {
          s.ingresses = items;
          s.ingresses_state = LoadState::Loaded;
          cx.emit(StateChanged::IngressesUpdated);
        }
        Ok(Err(e)) => s.ingresses_state = LoadState::Error(e.to_string()),
        Err(e) => s.ingresses_state = LoadState::Error(e.to_string()),
      });
    });
  })
  .detach();
}

pub fn get_ingress_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  let name_clone = name.clone();
  let namespace_clone = namespace.clone();

  let tokio_task = with_cluster(cx, move |client| async move {
    client.get_ingress_yaml(&name, &namespace).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    let yaml = match result {
      Ok(y) => y,
      Err(e) => format!("Error: {e}"),
    };

    cx.update(|cx| {
      state.update(cx, |_state, cx| {
        cx.emit(StateChanged::IngressYamlLoaded {
          name: name_clone,
          namespace: namespace_clone,
          yaml,
        });
      });
    });
  })
  .detach();
}

pub fn apply_ingress_yaml(name: String, namespace: String, yaml: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Applying ingress '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.apply_ingress_yaml(&name, &namespace, &yaml).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Ingress '{label}' applied"),
    format!("Failed to apply ingress '{label}'"),
    |(), cx| refresh_ingresses(cx),
  );
}

pub fn delete_ingress(name: String, namespace: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Deleting ingress '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.delete_ingress(&name, &namespace).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Ingress '{label}' deleted"),
    format!("Failed to delete ingress '{label}'"),
    |(), cx| refresh_ingresses(cx),
  );
}
