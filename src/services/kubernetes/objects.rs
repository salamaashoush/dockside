//! Listing, reading and changing any kind of Kubernetes object.

use dockside_core::kubernetes::{ConfigMapInfo, CronJobInfo, JobInfo, K8sKind, SecretInfo, StatefulSetInfo};
use gpui_kit::{App, Task};

use crate::services::{finish_operation, finish_operation_with, selected_namespace, start_task, with_cluster};
use crate::state::{LoadState, ObjectRef, StateChanged, StoredObject, docker_state};

/// List objects of one kind again. What is on screen stays until the answer
/// arrives, and stays if there is none.
pub fn refresh_objects<T: StoredObject>(cx: &mut App) {
  let state = docker_state(cx);
  let generation = state.read(cx).kube_context_generation;
  let namespace = selected_namespace(cx);
  let requested = namespace.clone();
  state.update(cx, |state, cx| {
    let load = T::stored_mut(state).1;
    if matches!(load, LoadState::NotLoaded) {
      *load = LoadState::Loading;
      cx.emit(StateChanged::ObjectsUpdated(T::KIND));
    }
  });

  let listing = with_cluster(cx, move |client| async move {
    client.list_objects::<T>(namespace.as_deref()).await
  });
  cx.spawn(async move |cx| {
    let result = listing.await.unwrap_or_else(|e| Err(e.into()));
    cx.update(|cx| {
      // The user moved on to another cluster or namespace meanwhile.
      if state.read(cx).kube_context_generation != generation || selected_namespace(cx) != requested {
        return;
      }
      state.update(cx, |state, cx| {
        let (items, load) = T::stored_mut(state);
        match result {
          Ok(listed) => {
            *items = listed;
            *load = LoadState::Loaded;
          }
          Err(err) => *load = LoadState::Error(format!("{err:#}")),
        }
        cx.emit(StateChanged::ObjectsUpdated(T::KIND));
      });
    });
  })
  .detach();
}

pub fn object_yaml<T: StoredObject>(object: &ObjectRef, cx: &mut App) -> Task<anyhow::Result<String>> {
  let (name, namespace) = (object.name.clone(), object.namespace.clone());
  let work = with_cluster(cx, move |client| async move {
    client.object_yaml::<T>(&name, &namespace).await
  });
  cx.spawn(async move |_| work.await.unwrap_or_else(|e| Err(e.into())))
}

pub fn apply_object_yaml<T: StoredObject>(
  object: &ObjectRef,
  yaml: String,
  cx: &mut App,
  on_finish: impl FnOnce(bool, &mut App) + 'static,
) {
  let ObjectRef { name, namespace, .. } = object.clone();
  let task_id = start_task(cx, format!("Applying {name}"));
  let work = {
    let name = name.clone();
    with_cluster(cx, move |client| async move {
      client.apply_object_yaml::<T>(&name, &namespace, &yaml).await
    })
  };
  finish_operation_with(
    cx,
    task_id,
    work,
    format!("Applied {name}"),
    format!("Couldn't apply {name}"),
    |applied, cx| {
      refresh_objects::<T>(cx);
      on_finish(applied.is_some(), cx);
    },
  );
}

pub fn delete_object<T: StoredObject>(name: &str, namespace: String, cx: &mut App) {
  let noun = T::KIND.noun();
  let task_id = start_task(cx, format!("Deleting {noun} {name}"));
  let work = {
    let name = name.to_string();
    with_cluster(cx, move |client| async move {
      client.delete_object::<T>(&name, &namespace).await
    })
  };
  finish_operation(
    cx,
    task_id,
    work,
    format!("Deleted {noun} {name}"),
    format!("Couldn't delete {noun} {name}"),
    |(), cx| refresh_objects::<T>(cx),
  );
}

/// Keys and values of a secret or config map, sorted by key.
pub fn object_data(object: &ObjectRef, cx: &mut App) -> Task<anyhow::Result<Vec<(String, String)>>> {
  let ObjectRef { kind, name, namespace } = object.clone();
  let work = with_cluster(cx, move |client| async move {
    if kind == K8sKind::Secret {
      client.read_secret_entries(&name, &namespace).await
    } else {
      client.read_configmap_entries(&name, &namespace).await
    }
  });
  cx.spawn(async move |_| work.await.unwrap_or_else(|e| Err(e.into())))
}

pub fn apply_configmap_data(
  object: &ObjectRef,
  entries: Vec<(String, String)>,
  cx: &mut App,
  on_finish: impl FnOnce(bool, &mut App) + 'static,
) {
  let ObjectRef { name, namespace, .. } = object.clone();
  let task_id = start_task(cx, format!("Saving {name}"));
  let work = {
    let name = name.clone();
    with_cluster(cx, move |client| async move {
      client.patch_configmap_data(&name, &namespace, &entries).await
    })
  };
  finish_operation_with(
    cx,
    task_id,
    work,
    format!("Saved {name}"),
    format!("Couldn't save {name}"),
    |saved, cx| {
      refresh_objects::<ConfigMapInfo>(cx);
      on_finish(saved.is_some(), cx);
    },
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
    |(), cx| refresh_objects::<StatefulSetInfo>(cx),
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

pub fn rollout_restart_daemonset(name: String, namespace: String, cx: &mut App) {
  rollout_restart_kind("DaemonSet", name, namespace, cx);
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
    |(), cx| refresh_objects::<SecretInfo>(cx),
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
    |(), cx| refresh_objects::<ConfigMapInfo>(cx),
  );
}

pub fn set_cronjob_suspend(name: &str, namespace: String, suspend: bool, cx: &mut App) {
  let (doing, done, verb) = if suspend {
    ("Suspending", "Suspended", "suspend")
  } else {
    ("Resuming", "Resumed", "resume")
  };
  let task_id = start_task(cx, format!("{doing} {name}"));
  let work = {
    let name = name.to_string();
    with_cluster(cx, move |client| async move {
      client.set_cronjob_suspend(&name, &namespace, suspend).await
    })
  };
  finish_operation(
    cx,
    task_id,
    work,
    format!("{done} {name}"),
    format!("Couldn't {verb} {name}"),
    |(), cx| refresh_objects::<CronJobInfo>(cx),
  );
}

/// Start a run of a cron job now, outside its schedule.
pub fn trigger_cronjob(name: &str, namespace: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Starting {name}"));
  let work = {
    let name = name.to_string();
    with_cluster(cx, move |client| async move {
      client.trigger_cronjob(&name, &namespace).await
    })
  };
  finish_operation(
    cx,
    task_id,
    work,
    format!("Started a run of {name}"),
    format!("Couldn't start {name}"),
    |_, cx| {
      refresh_objects::<CronJobInfo>(cx);
      refresh_objects::<JobInfo>(cx);
    },
  );
}
