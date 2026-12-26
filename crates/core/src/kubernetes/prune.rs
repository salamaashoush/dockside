use super::{KubeClient, PodPhase};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClusterPruneResult {
  pub pods: Vec<String>,
  /// What could not be deleted, and why.
  pub failures: Vec<String>,
}

fn is_system_namespace(namespace: &str) -> bool {
  matches!(namespace, "kube-system" | "kube-public" | "kube-node-lease")
}

impl KubeClient {
  /// Delete the pods that have ended, carrying on past individual failures.
  /// Without a namespace, looks in all but the cluster's own.
  pub async fn prune_finished_pods(&self, namespace: Option<&str>) -> ClusterPruneResult {
    let mut result = ClusterPruneResult::default();
    let pods = match self.list_pods(namespace).await {
      Ok(pods) => pods,
      Err(err) => {
        result.failures.push(format!("listing pods: {err:#}"));
        return result;
      }
    };
    let has_ended = |phase: &PodPhase| matches!(phase, PodPhase::Succeeded | PodPhase::Failed);
    let finished = pods
      .iter()
      .filter(|pod| has_ended(&pod.phase) && !is_system_namespace(&pod.namespace));
    for pod in finished {
      let path = format!("{}/{}", pod.namespace, pod.name);
      match self.delete_pod(&pod.name, &pod.namespace).await {
        Ok(()) => result.pods.push(path),
        Err(err) => result.failures.push(format!("pod {path}: {err:#}")),
      }
    }
    result
  }
}
