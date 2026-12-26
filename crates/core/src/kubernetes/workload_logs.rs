//! What several pods write, as one log.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use k8s_openapi::api::core::v1::Pod;
use kube::Api;
use kube::api::ListParams;
use tokio::sync::mpsc::{Sender, channel};
use tokio::task::JoinSet;

use crate::logs::{LogChunk, MOST_WRITERS, too_many_writers};

use super::{KubeClient, PodLogOptions, PodSelector};

const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// One run of one container.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Source {
  namespace: String,
  pod: String,
  container: String,
  restarts: i32,
}

/// The containers of `pod` that have started.
fn sources(pod: &Pod) -> Vec<Source> {
  let name = pod.metadata.name.clone().unwrap_or_default();
  let namespace = pod.metadata.namespace.clone().unwrap_or_default();
  let statuses = pod
    .status
    .iter()
    .flat_map(|status| status.container_statuses.iter().flatten());
  let started = statuses.filter(|status| {
    let state = status.state.as_ref();
    state.is_some_and(|state| state.running.is_some() || state.terminated.is_some())
  });
  started
    .map(|status| Source {
      namespace: namespace.clone(),
      pod: name.clone(),
      container: status.name.clone(),
      restarts: status.restart_count,
    })
    .collect()
}

/// What sets a pod apart from its siblings, whose names begin the same.
fn short_name(pod: &str) -> &str {
  pod.rsplit('-').next().unwrap_or(pod)
}

impl KubeClient {
  /// Follow every container of the pods `selector` selects, including those
  /// that start later.
  pub async fn stream_workload_logs(
    &self,
    namespace: &str,
    selector: &PodSelector,
    options: &PodLogOptions,
    lines: Sender<LogChunk>,
  ) -> Result<()> {
    let Some(selector) = selector.as_selector() else {
      return Ok(());
    };
    let pods: Api<Pod> = Api::namespaced(self.client.clone(), namespace);
    let params = ListParams::default().labels_from(selector);
    self.stream_logs_of(pods, params, short_name, options, lines).await
  }

  /// Follow every pod of a namespace, or of all of them.
  pub async fn stream_all_pod_logs(
    &self,
    namespace: Option<&str>,
    options: &PodLogOptions,
    lines: Sender<LogChunk>,
  ) -> Result<()> {
    let pods: Api<Pod> = match namespace {
      Some(namespace) => Api::namespaced(self.client.clone(), namespace),
      None => Api::all(self.client.clone()),
    };
    self
      .stream_logs_of(pods, ListParams::default(), |pod| pod, options, lines)
      .await
  }

  async fn stream_logs_of(
    &self,
    pods: Api<Pod>,
    params: ListParams,
    name_of: fn(&str) -> &str,
    options: &PodLogOptions,
    lines: Sender<LogChunk>,
  ) -> Result<()> {
    let mut known = HashSet::new();
    let mut following = JoinSet::new();
    let mut is_first = true;
    let mut has_told = false;
    loop {
      let mut found: Vec<Source> = pods.list(&params).await?.items.iter().flat_map(sources).collect();
      let mut containers: HashMap<(String, String), HashSet<String>> = HashMap::new();
      for source in &found {
        let pod = (source.namespace.clone(), source.pod.clone());
        containers.entry(pod).or_default().insert(source.container.clone());
      }
      let has_sidecars = containers.values().any(|containers| containers.len() > 1);
      found.retain(|source| !known.contains(source));
      let room = MOST_WRITERS.saturating_sub(following.len());
      if found.len() > room {
        found.truncate(room);
        if !std::mem::replace(&mut has_told, true) {
          lines.send(too_many_writers()).await.ok();
        }
      }
      known.extend(found.iter().cloned());
      for source in found {
        let name = name_of(&source.pod);
        let label: Arc<str> = if has_sidecars {
          format!("{name} {}", source.container).into()
        } else {
          name.into()
        };
        let options = PodLogOptions {
          container: Some(source.container),
          // One that started just now has said nothing that was missed.
          tail_lines: options.tail_lines.filter(|_| is_first),
          ..options.clone()
        };
        let (client, lines) = (self.clone(), lines.clone());
        following.spawn(async move {
          let (sender, mut written) = channel::<LogChunk>(64);
          let pass_on = async {
            while let Some(line) = written.recv().await {
              if lines.send(line.from_source(&label)).await.is_err() {
                break;
              }
            }
          };
          let follow = client.stream_pod_logs(&source.pod, &source.namespace, &options, sender);
          tokio::join!(follow, pass_on)
        });
      }
      is_first = false;
      tokio::select! {
        () = lines.closed() => return Ok(()),
        () = tokio::time::sleep(LOOK_AGAIN) => {}
      }
      while following.try_join_next().is_some() {}
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn siblings_are_told_apart_by_the_end_of_their_names() {
    assert_eq!(short_name("web-6cdfbc4c99-2sfq7"), "2sfq7");
    assert_eq!(short_name("db-0"), "0");
    assert_eq!(short_name("standalone"), "standalone");
  }

  #[test]
  fn a_restarted_container_is_a_new_source() {
    let pod = |restarts: i32| -> Pod {
      serde_json::from_value(serde_json::json!({
        "metadata": { "name": "web-1" },
        "status": { "containerStatuses": [
          { "name": "app", "image": "", "imageID": "", "ready": true, "restartCount": restarts,
            "state": { "running": {} } },
          { "name": "waiting", "image": "", "imageID": "", "ready": false, "restartCount": 0,
            "state": { "waiting": {} } },
        ] },
      }))
      .unwrap()
    };
    assert_eq!(sources(&pod(0)).len(), 1);
    assert_ne!(sources(&pod(0)), sources(&pod(1)));
  }
}
