//! What all pods of a workload write, as one log.

use std::collections::HashSet;
use std::time::Duration;

use anyhow::Result;
use k8s_openapi::api::core::v1::Pod;
use kube::Api;
use kube::api::ListParams;
use tokio::sync::mpsc::{Sender, channel};
use tokio::task::JoinSet;

use super::{KubeClient, PodLogOptions, PodSelector};

const LOOK_AGAIN: Duration = Duration::from_secs(3);
/// Colors of a terminal that are readable on dark and light.
const COLORS: [u8; 6] = [36, 33, 35, 32, 34, 31];

/// One run of one container.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Source {
  pod: String,
  container: String,
  restarts: i32,
}

/// The containers of `pod` that have started.
fn sources(pod: &Pod) -> Vec<Source> {
  let name = pod.metadata.name.clone().unwrap_or_default();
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
  /// that start later. Each line begins with where it comes from.
  pub async fn stream_workload_logs(
    &self,
    namespace: &str,
    selector: &PodSelector,
    options: &PodLogOptions,
    lines: Sender<Vec<u8>>,
  ) -> Result<()> {
    let Some(selector) = selector.as_selector() else {
      return Ok(());
    };
    let pods: Api<Pod> = Api::namespaced(self.client.clone(), namespace);
    let params = ListParams::default().labels_from(selector);
    let mut known = HashSet::new();
    let mut following = JoinSet::new();
    let mut is_first = true;
    loop {
      let mut found: Vec<Source> = pods.list(&params).await?.items.iter().flat_map(sources).collect();
      found.retain(|source| known.insert(source.clone()));
      let has_sidecars = known
        .iter()
        .any(|a| known.iter().any(|b| a.pod == b.pod && a.container != b.container));
      for source in found {
        let color = COLORS[known.iter().filter(|other| other.pod < source.pod).count() % COLORS.len()];
        let name = short_name(&source.pod);
        let prefix = if has_sidecars {
          format!("\x1b[{color}m{name} {}\x1b[0m ", source.container)
        } else {
          format!("\x1b[{color}m{name}\x1b[0m ")
        };
        let options = PodLogOptions {
          container: Some(source.container),
          // One that started just now has said nothing that was missed.
          tail_lines: options.tail_lines.filter(|_| is_first),
          ..options.clone()
        };
        let (client, namespace, lines) = (self.clone(), namespace.to_string(), lines.clone());
        following.spawn(async move {
          let (sender, mut written) = channel::<Vec<u8>>(64);
          let pass_on = async {
            while let Some(line) = written.recv().await {
              if lines.send([prefix.as_bytes(), &line].concat()).await.is_err() {
                break;
              }
            }
          };
          let follow = client.stream_pod_logs(&source.pod, &namespace, &options, sender);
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
