//! Emptying a node the way `kubectl drain` does.

use std::time::Duration;

use anyhow::{Context, Result};
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, EvictParams, ListParams};

use super::KubeClient;

/// How long to keep asking for pods that a disruption budget protects.
const PATIENCE: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(5);

/// What became of the pods on a drained node. Pods are named
/// `namespace/name`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrainOutcome {
  pub evicted: usize,
  /// Left alone, because nothing would create them again elsewhere.
  pub unmanaged: Vec<String>,
  /// Still there, with the reason the cluster gave.
  pub refused: Vec<(String, String)>,
}

impl DrainOutcome {
  /// One line about the pods that stayed, if any did.
  pub fn remaining(&self) -> Option<String> {
    let mut parts = Vec::new();
    if !self.unmanaged.is_empty() {
      parts.push(format!(
        "{} left because nothing would recreate them",
        self.unmanaged.join(", ")
      ));
    }
    for (pod, reason) in &self.refused {
      parts.push(format!("{pod}: {reason}"));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
  Evict,
  /// Bound to the node, so it would come straight back.
  Stay,
  Unmanaged,
}

fn fate(pod: &Pod) -> Fate {
  let is_mirror = pod
    .metadata
    .annotations
    .as_ref()
    .is_some_and(|annotations| annotations.contains_key("kubernetes.io/config.mirror"));
  let controller = pod
    .metadata
    .owner_references
    .iter()
    .flatten()
    .find(|owner| owner.controller == Some(true));
  let phase = pod.status.as_ref().and_then(|status| status.phase.as_deref());
  match controller {
    _ if is_mirror => Fate::Stay,
    // It has nothing left to lose.
    _ if matches!(phase, Some("Succeeded" | "Failed")) => Fate::Evict,
    Some(owner) if owner.kind == "DaemonSet" => Fate::Stay,
    Some(_) => Fate::Evict,
    None => Fate::Unmanaged,
  }
}

impl KubeClient {
  /// Stop scheduling onto the node, then evict its pods. Eviction respects
  /// disruption budgets, unlike deleting; pods a budget protects are asked for
  /// again until [`PATIENCE`] runs out.
  pub async fn drain_node(&self, name: &str) -> Result<DrainOutcome> {
    self.set_node_unschedulable(name, true).await?;
    let on_node = ListParams::default().fields(&format!("spec.nodeName={name}"));
    let pods = Api::<Pod>::all(self.client.clone())
      .list(&on_node)
      .await
      .with_context(|| format!("Failed to list pods on node {name}"))?;

    let mut outcome = DrainOutcome::default();
    let mut waiting = Vec::new();
    for pod in pods {
      let name = pod.metadata.name.clone().unwrap_or_default();
      let namespace = pod.metadata.namespace.clone().unwrap_or_default();
      match fate(&pod) {
        Fate::Evict => waiting.push((namespace, name)),
        Fate::Unmanaged => outcome.unmanaged.push(format!("{namespace}/{name}")),
        Fate::Stay => {}
      }
    }

    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
      let mut refused = Vec::new();
      for (namespace, name) in std::mem::take(&mut waiting) {
        let api: Api<Pod> = Api::namespaced(self.client.clone(), &namespace);
        match api.evict(&name, &EvictParams::default()).await {
          Ok(_) => outcome.evicted += 1,
          // Gone already.
          Err(kube::Error::Api(status)) if status.code == 404 => outcome.evicted += 1,
          Err(kube::Error::Api(status)) if status.code == 429 => {
            refused.push((format!("{namespace}/{name}"), status.message.clone()));
            waiting.push((namespace, name));
          }
          Err(err) => outcome.refused.push((format!("{namespace}/{name}"), err.to_string())),
        }
      }
      if waiting.is_empty() {
        break;
      }
      if tokio::time::Instant::now() + RETRY > deadline {
        outcome.refused.extend(refused);
        break;
      }
      tokio::time::sleep(RETRY).await;
    }
    Ok(outcome)
  }
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  fn pod(metadata: &serde_json::Value, phase: &str) -> Pod {
    serde_json::from_value(json!({ "metadata": metadata, "status": { "phase": phase } })).unwrap()
  }

  fn owned_by(kind: &str) -> serde_json::Value {
    json!({ "ownerReferences": [
      { "apiVersion": "apps/v1", "kind": kind, "name": "owner", "uid": "1", "controller": true }
    ] })
  }

  #[test]
  fn only_pods_that_come_back_elsewhere_are_evicted() {
    assert_eq!(fate(&pod(&owned_by("ReplicaSet"), "Running")), Fate::Evict);
    assert_eq!(fate(&pod(&owned_by("DaemonSet"), "Running")), Fate::Stay);
    assert_eq!(fate(&pod(&json!({ "name": "alone" }), "Running")), Fate::Unmanaged);
    assert_eq!(fate(&pod(&json!({ "name": "alone" }), "Succeeded")), Fate::Evict);
    let mirror = json!({ "annotations": { "kubernetes.io/config.mirror": "abc" } });
    assert_eq!(fate(&pod(&mirror, "Running")), Fate::Stay);
  }

  #[test]
  fn what_stayed_is_explained() {
    let mut outcome = DrainOutcome {
      evicted: 3,
      ..DrainOutcome::default()
    };
    assert_eq!(outcome.remaining(), None);
    outcome.unmanaged.push("shop/debug".into());
    outcome.refused.push(("shop/web".into(), "budget".into()));
    let text = outcome.remaining().unwrap();
    assert!(
      text.contains("shop/debug") && text.contains("shop/web: budget"),
      "{text}"
    );
  }
}
