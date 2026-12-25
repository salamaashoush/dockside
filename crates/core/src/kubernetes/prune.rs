use super::{KubeClient, PodPhase};

/// What to delete from one namespace, or from all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClusterPrune {
  /// `None` means every namespace except the cluster's own.
  pub namespace: Option<String>,
  pub finished_pods: bool,
  pub all_pods: bool,
  pub deployments: bool,
  pub services: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClusterPruneResult {
  pub pods: Vec<String>,
  pub deployments: Vec<String>,
  pub services: Vec<String>,
  /// What could not be deleted, and why.
  pub failures: Vec<String>,
}

fn is_system_namespace(namespace: &str) -> bool {
  matches!(namespace, "kube-system" | "kube-public" | "kube-node-lease")
}

impl KubeClient {
  /// Delete what `prune` selects, carrying on past individual failures.
  pub async fn prune(&self, prune: &ClusterPrune) -> ClusterPruneResult {
    let namespace = prune.namespace.as_deref();
    let mut result = ClusterPruneResult::default();

    // Deployments go first: deleting them removes their pods too.
    if prune.deployments {
      match self.list_deployments(namespace).await {
        Ok(items) => {
          for item in items.iter().filter(|d| !is_system_namespace(&d.namespace)) {
            let path = format!("{}/{}", item.namespace, item.name);
            match self.delete_deployment(&item.name, &item.namespace).await {
              Ok(()) => result.deployments.push(path),
              Err(err) => result.failures.push(format!("deployment {path}: {err:#}")),
            }
          }
        }
        Err(err) => result.failures.push(format!("listing deployments: {err:#}")),
      }
    }

    if prune.services {
      match self.list_services(namespace).await {
        Ok(items) => {
          let is_api_server = |ns: &str, name: &str| ns == "default" && name == "kubernetes";
          for item in items
            .iter()
            .filter(|s| !is_system_namespace(&s.namespace) && !is_api_server(&s.namespace, &s.name))
          {
            let path = format!("{}/{}", item.namespace, item.name);
            match self.delete_service(&item.name, &item.namespace).await {
              Ok(()) => result.services.push(path),
              Err(err) => result.failures.push(format!("service {path}: {err:#}")),
            }
          }
        }
        Err(err) => result.failures.push(format!("listing services: {err:#}")),
      }
    }

    if prune.finished_pods || prune.all_pods {
      match self.list_pods(namespace).await {
        Ok(items) => {
          for item in items.iter().filter(|p| {
            !is_system_namespace(&p.namespace)
              && (prune.all_pods || matches!(p.phase, PodPhase::Succeeded | PodPhase::Failed))
          }) {
            let path = format!("{}/{}", item.namespace, item.name);
            match self.delete_pod(&item.name, &item.namespace).await {
              Ok(()) => result.pods.push(path),
              Err(err) => result.failures.push(format!("pod {path}: {err:#}")),
            }
          }
        }
        Err(err) => result.failures.push(format!("listing pods: {err:#}")),
      }
    }
    result
  }
}
