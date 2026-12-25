//! Kubernetes Secret operations

use gpui_kit::App;

use crate::services::{finish_operation, start_task, with_cluster};
use crate::state::{LoadState, StateChanged, docker_state};

pub fn refresh_secrets(cx: &mut App) {
  let state = docker_state(cx);
  let is_initial = matches!(state.read(cx).secrets_state, LoadState::NotLoaded);
  if is_initial {
    state.update(cx, |s, _| {
      s.secrets_state = LoadState::Loading;
    });
  }

  let selected_ns = state.read(cx).selected_namespace.clone();
  let namespace = if selected_ns == "all" { None } else { Some(selected_ns) };

  let ctx_gen = state.read(cx).kube_context_generation;
  let tokio_task = with_cluster(cx, move |client| async move {
    client.list_secrets(namespace.as_deref()).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |s, cx| match result {
        Ok(Ok(items)) => {
          s.secrets = items;
          s.secrets_state = LoadState::Loaded;
          cx.emit(StateChanged::SecretsUpdated);
        }
        Ok(Err(e)) => {
          s.secrets_state = LoadState::Error(e.to_string());
        }
        Err(e) => {
          s.secrets_state = LoadState::Error(e.to_string());
        }
      });
    });
  })
  .detach();
}

pub fn get_secret_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  let name_clone = name.clone();
  let namespace_clone = namespace.clone();

  let tokio_task = with_cluster(cx, move |client| async move {
    client.get_secret_yaml(&name, &namespace).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    let yaml = match result {
      Ok(y) => y,
      Err(e) => format!("Error: {e}"),
    };
    cx.update(|cx| {
      state.update(cx, |_state, cx| {
        cx.emit(StateChanged::SecretYamlLoaded {
          name: name_clone,
          namespace: namespace_clone,
          yaml,
        });
      });
    });
  })
  .detach();
}

pub fn apply_secret_yaml(name: String, namespace: String, yaml: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Applying secret '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.apply_secret_yaml(&name, &namespace, &yaml).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Secret '{label}' applied"),
    format!("Failed to apply secret '{label}'"),
    |(), cx| refresh_secrets(cx),
  );
}

pub fn create_secret(name: String, namespace: String, entries: Vec<(String, String)>, cx: &mut App) {
  let task_id = start_task(cx, format!("Creating secret '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.create_secret(&name, &namespace, &entries).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Secret '{label}' created"),
    format!("Failed to create secret '{label}'"),
    |(), cx| refresh_secrets(cx),
  );
}

pub fn delete_secret(name: String, namespace: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Deleting secret '{name}'..."));
  let label = name.clone();

  let tokio_task = with_cluster(cx, move |client| async move {
    client.delete_secret(&name, &namespace).await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Secret '{label}' deleted"),
    format!("Failed to delete secret '{label}'"),
    |(), cx| refresh_secrets(cx),
  );
}

pub fn load_secret_entries(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  let label = name.clone();
  let ns = namespace.clone();

  let tokio_task = with_cluster(cx, move |client| async move {
    client.read_secret_entries(&name, &namespace).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    let entries = match result {
      Ok(v) => v,
      Err(e) => vec![("error".to_string(), e.to_string())],
    };
    cx.update(|cx| {
      state.update(cx, |_s, cx| {
        cx.emit(StateChanged::SecretEntriesLoaded {
          name: label,
          namespace: ns,
          entries,
        });
      });
    });
  })
  .detach();
}
