//! Kubernetes `ConfigMap` operations

use gpui_kit::App;

use crate::services::{finish_operation, start_task, with_cluster};
use crate::state::{LoadState, StateChanged, docker_state};

pub fn refresh_configmaps(cx: &mut App) {
  let state = docker_state(cx);
  let is_initial = matches!(state.read(cx).configmaps_state, LoadState::NotLoaded);
  if is_initial {
    state.update(cx, |s, _| {
      s.configmaps_state = LoadState::Loading;
    });
  }

  let selected_ns = state.read(cx).selected_namespace.clone();
  let namespace = if selected_ns == "all" { None } else { Some(selected_ns) };

  let ctx_gen = state.read(cx).kube_context_generation;
  let tokio_task = with_cluster(cx, move |client| async move {
    client.list_configmaps(namespace.as_deref()).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |s, cx| match result {
        Ok(Ok(items)) => {
          s.configmaps = items;
          s.configmaps_state = LoadState::Loaded;
          cx.emit(StateChanged::ConfigMapsUpdated);
        }
        Ok(Err(e)) => {
          s.configmaps_state = LoadState::Error(e.to_string());
        }
        Err(e) => {
          s.configmaps_state = LoadState::Error(e.to_string());
        }
      });
    });
  })
  .detach();
}

pub fn get_configmap_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  let name_clone = name.clone();
  let namespace_clone = namespace.clone();

  let tokio_task = with_cluster(cx, move |client| async move {
    client.get_configmap_yaml(&name, &namespace).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    let yaml = match result {
      Ok(y) => y,
      Err(e) => format!("Error: {e}"),
    };
    cx.update(|cx| {
      state.update(cx, |_state, cx| {
        cx.emit(StateChanged::ConfigMapYamlLoaded {
          name: name_clone,
          namespace: namespace_clone,
          yaml,
        });
      });
    });
  })
  .detach();
}

pub fn apply_configmap_yaml(name: String, namespace: String, yaml: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Applying configmap '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.apply_configmap_yaml(&name, &namespace, &yaml).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("ConfigMap '{label}' applied"),
    format!("Failed to apply configmap '{label}'"),
    |(), cx| refresh_configmaps(cx),
  );
}

pub fn apply_configmap_data(name: String, namespace: String, entries: Vec<(String, String)>, cx: &mut App) {
  let task_id = start_task(cx, format!("Updating configmap '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.patch_configmap_data(&name, &namespace, &entries).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("ConfigMap '{label}' updated"),
    format!("Failed to update configmap '{label}'"),
    |(), cx| refresh_configmaps(cx),
  );
}

pub fn create_configmap(name: String, namespace: String, entries: Vec<(String, String)>, cx: &mut App) {
  let task_id = start_task(cx, format!("Creating configmap '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.create_configmap(&name, &namespace, &entries).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("ConfigMap '{label}' created"),
    format!("Failed to create configmap '{label}'"),
    |(), cx| refresh_configmaps(cx),
  );
}

pub fn delete_configmap(name: String, namespace: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Deleting configmap '{name}'..."));
  let label = name.clone();

  let tokio_task = with_cluster(cx, move |client| async move {
    client.delete_configmap(&name, &namespace).await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("ConfigMap '{label}' deleted"),
    format!("Failed to delete configmap '{label}'"),
    |(), cx| refresh_configmaps(cx),
  );
}

pub fn load_configmap_entries(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  let label = name.clone();
  let ns = namespace.clone();

  let tokio_task = with_cluster(cx, move |client| async move {
    client.read_configmap_entries(&name, &namespace).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    let entries = match result {
      Ok(v) => v,
      Err(e) => vec![("error".to_string(), e.to_string())],
    };
    cx.update(|cx| {
      state.update(cx, |_s, cx| {
        cx.emit(StateChanged::ConfigMapEntriesLoaded {
          name: label,
          namespace: ns,
          entries,
        });
      });
    });
  })
  .detach();
}
