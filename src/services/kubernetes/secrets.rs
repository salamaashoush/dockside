//! Kubernetes Secret operations

use gpui_kit::App;

use crate::services::{Tokio, complete_task, fail_task, start_task};
use crate::state::{LoadState, StateChanged, docker_state};

use super::super::core::{DispatcherEvent, dispatcher};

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
  let tokio_task = Tokio::spawn(cx, async move {
    let client = crate::kubernetes::KubeClient::new().await?;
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

  let tokio_task = Tokio::spawn(cx, async move {
    let client = crate::kubernetes::KubeClient::new().await?;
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
  let disp = dispatcher(cx);
  let label = name.clone();
  let tokio_task = Tokio::spawn(cx, async move {
    let client = crate::kubernetes::KubeClient::new().await?;
    client.apply_secret_yaml(&name, &namespace, &yaml).await
  });
  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| match result {
      Ok(()) => {
        complete_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Secret '{label}' applied"),
          });
        });
        refresh_secrets(cx);
      }
      Err(e) => {
        fail_task(cx, task_id, e.to_string());
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Failed to apply secret '{label}': {e}"),
          });
        });
      }
    });
  })
  .detach();
}

pub fn create_secret(name: String, namespace: String, entries: Vec<(String, String)>, cx: &mut App) {
  let task_id = start_task(cx, format!("Creating secret '{name}'..."));
  let disp = dispatcher(cx);
  let label = name.clone();
  let tokio_task = Tokio::spawn(cx, async move {
    let client = crate::kubernetes::KubeClient::new().await?;
    client.create_secret(&name, &namespace, &entries).await
  });
  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| match result {
      Ok(()) => {
        complete_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Secret '{label}' created"),
          });
        });
        refresh_secrets(cx);
      }
      Err(e) => {
        fail_task(cx, task_id, e.to_string());
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Failed to create secret '{label}': {e}"),
          });
        });
      }
    });
  })
  .detach();
}

pub fn delete_secret(name: String, namespace: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Deleting secret '{name}'..."));
  let disp = dispatcher(cx);
  let label = name.clone();

  let tokio_task = Tokio::spawn(cx, async move {
    let client = crate::kubernetes::KubeClient::new().await?;
    client.delete_secret(&name, &namespace).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    cx.update(|cx| match result {
      Ok(()) => {
        complete_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: format!("Secret '{label}' deleted"),
          });
        });
        refresh_secrets(cx);
      }
      Err(e) => {
        fail_task(cx, task_id, e.to_string());
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Failed to delete secret '{label}': {e}"),
          });
        });
      }
    });
  })
  .detach();
}

pub fn load_secret_entries(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  let label = name.clone();
  let ns = namespace.clone();

  let tokio_task = Tokio::spawn(cx, async move {
    let client = crate::kubernetes::KubeClient::new().await?;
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
