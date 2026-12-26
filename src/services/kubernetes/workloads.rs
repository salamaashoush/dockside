//! Operations on pods and the workloads that own them.

use dockside_core::kubernetes::{
  CreateDeploymentOptions, CreateServiceOptions, K8sKind, KubeClient, PodLogOptions, PodSelector,
};
use gpui_kit::{App, Task};

use super::refresh_kind;
use crate::services::{finish_operation, start_task, with_cluster};
use crate::state::{ObjectRef, StateChanged, docker_state, settings_state};
use dockside_core::logs::LogChunk;
use tokio::sync::mpsc::Sender;

/// What an operation says while it runs and when it ends, such as
/// `("Restarting", "Restarted", "restart")`.
type Verbs = (&'static str, &'static str, &'static str);

fn operate<F, Fut, R>(verbs: Verbs, subject: &str, refresh: &'static [K8sKind], cx: &mut App, work: F)
where
  F: FnOnce(KubeClient) -> Fut + Send + 'static,
  Fut: Future<Output = anyhow::Result<R>> + Send,
  R: Send + 'static,
{
  let (doing, done, infinitive) = verbs;
  let task_id = start_task(cx, format!("{doing} {subject}"));
  let work = with_cluster(cx, work);
  finish_operation(
    cx,
    task_id,
    work,
    format!("{done} {subject}"),
    format!("Couldn't {infinitive} {subject}"),
    move |_, cx| {
      for kind in refresh {
        refresh_kind(*kind, cx);
      }
    },
  );
}

const DEPLOYMENT_AND_PODS: &[K8sKind] = &[K8sKind::Deployment, K8sKind::Pod];

pub fn restart_pod(name: String, namespace: String, cx: &mut App) {
  let subject = name.clone();
  operate(
    ("Restarting", "Restarted", "restart"),
    &subject,
    &[K8sKind::Pod],
    cx,
    |client| async move { client.restart_pod(&name, &namespace).await },
  );
}

pub fn force_delete_pod(name: String, namespace: String, cx: &mut App) {
  let subject = format!("pod {name}");
  operate(
    ("Force deleting", "Force deleted", "force delete"),
    &subject,
    &[K8sKind::Pod],
    cx,
    |client| async move { client.force_delete_pod(&name, &namespace).await },
  );
}

/// Restart the pods of a workload one by one, without downtime.
pub fn rollout_restart(object: &ObjectRef, cx: &mut App) {
  let ObjectRef { kind, name, namespace } = object.clone();
  operate(
    ("Restarting", "Restarted", "restart"),
    &object.name,
    &[K8sKind::Pod],
    cx,
    move |client| async move { client.rollout_restart_apps(kind.api_name(), &name, &namespace).await },
  );
}

pub fn scale_workload(object: &ObjectRef, replicas: i32, cx: &mut App) {
  let ObjectRef { kind, name, namespace } = object.clone();
  let task_id = start_task(cx, format!("Scaling {name}"));
  let subject = name.clone();
  let work = with_cluster(cx, move |client| async move {
    if kind == K8sKind::StatefulSet {
      client.scale_statefulset(&name, &namespace, replicas).await
    } else {
      client.scale_deployment(&name, &namespace, replicas).await.map(drop)
    }
  });
  finish_operation(
    cx,
    task_id,
    work,
    format!("Scaled {subject} to {replicas}"),
    format!("Couldn't scale {subject}"),
    move |(), cx| {
      refresh_kind(kind, cx);
      refresh_kind(K8sKind::Pod, cx);
    },
  );
}

pub fn rollback_deployment(name: String, namespace: String, cx: &mut App) {
  let subject = name.clone();
  operate(
    ("Rolling back", "Rolled back", "roll back"),
    &subject,
    DEPLOYMENT_AND_PODS,
    cx,
    |client| async move { client.rollback_deployment(&name, &namespace).await },
  );
}

pub fn create_deployment(options: CreateDeploymentOptions, cx: &mut App) {
  let subject = format!("deployment {}", options.name);
  operate(
    ("Creating", "Created", "create"),
    &subject,
    DEPLOYMENT_AND_PODS,
    cx,
    |client| async move { client.create_deployment(options).await },
  );
}

pub fn create_service(options: CreateServiceOptions, cx: &mut App) {
  let subject = format!("service {}", options.name);
  operate(
    ("Creating", "Created", "create"),
    &subject,
    &[K8sKind::Service],
    cx,
    |client| async move { client.create_service(options).await },
  );
}

pub fn describe_pod(object: &ObjectRef, cx: &mut App) -> Task<anyhow::Result<String>> {
  let ObjectRef { name, namespace, .. } = object.clone();
  let work = with_cluster(
    cx,
    move |client| async move { client.describe_pod(&name, &namespace).await },
  );
  cx.spawn(async move |_| work.await.unwrap_or_else(|e| Err(e.into())))
}

/// Whose logs to follow.
#[derive(Clone)]
pub enum LogSource {
  Pod {
    name: String,
    container: Option<String>,
    /// The run before the last restart.
    previous: bool,
  },
  /// All pods this selects, as one.
  Pods(PodSelector),
}

/// Write logs into `chunks` until the returned task is dropped.
pub fn follow_logs(
  source: LogSource,
  namespace: String,
  chunks: Sender<LogChunk>,
  cx: &mut App,
) -> Task<anyhow::Result<()>> {
  #[cfg(feature = "driver")]
  if crate::services::is_demo() {
    return crate::demo::write_logs(&chunks);
  }
  let tail = settings_state(cx).read(cx).settings.max_log_lines;
  let options = PodLogOptions {
    tail_lines: i64::try_from(tail).ok(),
    ..PodLogOptions::default()
  };
  let work = with_cluster(cx, move |client| async move {
    match source {
      LogSource::Pod {
        name,
        container,
        previous,
      } => {
        let options = PodLogOptions {
          container,
          previous,
          ..options
        };
        client.stream_pod_logs(&name, &namespace, &options, chunks).await
      }
      LogSource::Pods(selector) => {
        client
          .stream_workload_logs(&namespace, &selector, &options, chunks)
          .await
      }
    }
  });
  cx.spawn(async move |_| work.await.unwrap_or_else(|err| Err(err.into())))
}

/// Write what all pods of the selected namespace write into `chunks` until the
/// returned task is dropped.
pub fn follow_all_pods(chunks: Sender<LogChunk>, cx: &mut App) -> Task<anyhow::Result<()>> {
  #[cfg(feature = "driver")]
  if crate::services::is_demo() {
    return crate::demo::write_logs(&chunks);
  }
  let tail = settings_state(cx).read(cx).settings.max_log_lines;
  let options = PodLogOptions {
    tail_lines: i64::try_from(tail.min(crate::services::PAST_OF_EACH)).ok(),
    ..PodLogOptions::default()
  };
  let namespace = crate::services::selected_namespace(cx);
  let work = with_cluster(cx, move |client| async move {
    client.stream_all_pod_logs(namespace.as_deref(), &options, chunks).await
  });
  cx.spawn(async move |_| work.await.unwrap_or_else(|err| Err(err.into())))
}

/// Ask the metrics server for CPU and memory per pod. Clusters without one
/// simply have no numbers.
pub fn refresh_pod_metrics(cx: &mut App) {
  let state = docker_state(cx);
  let generation = state.read(cx).kube_context_generation;
  let work = with_cluster(cx, move |client| async move { Ok(client.pod_metrics().await.ok()) });
  cx.spawn(async move |cx| {
    let metrics = work.await.ok().and_then(Result::ok).flatten();
    cx.update(|cx| {
      state.update(cx, |state, cx| {
        if state.kube_context_generation != generation {
          return;
        }
        match metrics {
          Some(metrics) => state.set_pod_metrics(metrics),
          None => state.clear_pod_metrics(),
        }
        cx.emit(StateChanged::PodMetricsUpdated);
      });
    });
  })
  .detach();
}
