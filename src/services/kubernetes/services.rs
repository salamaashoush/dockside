//! Kubernetes service operations

use gpui_kit::App;

use crate::services::{complete_task, fail_task, finish_operation, start_task, with_cluster};
use crate::state::{StateChanged, docker_state};

use super::super::core::{DispatcherEvent, dispatcher};

/// Refresh services list
pub fn refresh_services(cx: &mut App) {
  use crate::state::LoadState;

  let state = docker_state(cx);

  // Only show loading state on initial load, not on background refreshes
  let is_initial_load = matches!(state.read(cx).services_state, LoadState::NotLoaded);
  if is_initial_load {
    state.update(cx, |state, _cx| {
      state.set_services_loading();
    });
  }

  let selected_ns = state.read(cx).selected_namespace.clone();
  let namespace = if selected_ns == "all" { None } else { Some(selected_ns) };

  let ctx_gen = state.read(cx).kube_context_generation;
  let tokio_task = with_cluster(cx, move |client| async move {
    client.list_services(namespace.as_deref()).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await;

    cx.update(|cx| {
      if state.read(cx).kube_context_generation != ctx_gen {
        return;
      }
      state.update(cx, |state, cx| match result {
        Ok(Ok(services)) => {
          state.set_k8s_error(None);
          state.set_services(services);
          cx.emit(StateChanged::ServicesUpdated);
        }
        Ok(Err(e)) => {
          let error_msg = e.to_string();
          state.set_k8s_error(Some(error_msg.clone()));
          state.set_services_error(error_msg);
        }
        Err(join_err) => {
          let error_msg = join_err.to_string();
          state.set_k8s_error(Some(error_msg.clone()));
          state.set_services_error(error_msg);
        }
      });
    });
  })
  .detach();
}

/// Delete a service
pub fn delete_service(name: String, namespace: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Deleting service '{name}'..."));
  let name_clone = name.clone();
  let _state = docker_state(cx);

  let tokio_task = with_cluster(cx, move |client| async move {
    client.delete_service(&name, &namespace).await
  });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Service '{name_clone}' deleted"),
    format!("Failed to delete service '{name_clone}'"),
    |(), cx| refresh_services(cx),
  );
}

/// Get service YAML
pub fn get_service_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  let name_clone = name.clone();
  let namespace_clone = namespace.clone();

  let tokio_task = with_cluster(cx, move |client| async move {
    client.get_service_yaml(&name, &namespace).await
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
    let yaml = match result {
      Ok(y) => y,
      Err(e) => format!("Error: {e}"),
    };

    cx.update(|cx| {
      state.update(cx, |_state, cx| {
        cx.emit(StateChanged::ServiceYamlLoaded {
          service_name: name_clone,
          namespace: namespace_clone,
          yaml,
        });
      });
    });
  })
  .detach();
}

/// Create a new Kubernetes service
pub fn apply_service_yaml(name: String, namespace: String, yaml: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Applying service '{name}'..."));
  let label = name.clone();
  let tokio_task = with_cluster(cx, move |client| async move {
    client.apply_service_yaml(&name, &namespace, &yaml).await
  });
  finish_operation(
    cx,
    task_id,
    tokio_task,
    format!("Service '{label}' applied"),
    format!("Failed to apply service '{label}'"),
    |(), cx| refresh_services(cx),
  );
}

pub fn create_service(options: dockside_core::kubernetes::CreateServiceOptions, cx: &mut App) {
  let task_id = start_task(cx, format!("Creating service '{}'...", options.name));
  let name = options.name.clone();
  let disp = dispatcher(cx);

  let tokio_task = with_cluster(cx, move |client| async move { client.create_service(options).await });

  cx.spawn(async move |cx| {
    let result = tokio_task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));

    cx.update(|cx| match result {
      Ok(msg) => {
        complete_task(cx, task_id);
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted { message: msg });
        });
        refresh_services(cx);
      }
      Err(e) => {
        fail_task(cx, task_id, e.to_string());
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: format!("Failed to create service '{name}': {e}"),
          });
        });
      }
    });
  })
  .detach();
}
