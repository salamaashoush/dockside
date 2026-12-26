use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Hash)]
pub enum CurrentView {
  #[default]
  Dashboard,
  Containers,
  Compose,
  Volumes,
  Images,
  Builds,
  Networks,
  Cluster,
  Nodes,
  Events,
  Namespaces,
  Clusters,
  Workloads,
  Pods,
  Networking,
  Services,
  Ingresses,
  Forwards,
  Releases,
  Deployments,
  StatefulSets,
  DaemonSets,
  Jobs,
  CronJobs,
  Config,
  Secrets,
  ConfigMaps,
  Pvcs,
  Storage,
  Machines,
  /// Called `Prune` in settings saved by earlier versions.
  #[serde(alias = "Prune")]
  CleanUp,
  Models,
  ActivityMonitor,
  Logs,
  Settings,
}

impl CurrentView {
  pub const fn is_kubernetes(self) -> bool {
    matches!(
      self,
      Self::Cluster
        | Self::Nodes
        | Self::Events
        | Self::Namespaces
        | Self::Clusters
        | Self::Workloads
        | Self::Pods
        | Self::Networking
        | Self::Services
        | Self::Ingresses
        | Self::Forwards
        | Self::Releases
        | Self::Deployments
        | Self::StatefulSets
        | Self::DaemonSets
        | Self::Jobs
        | Self::CronJobs
        | Self::Config
        | Self::Secrets
        | Self::ConfigMaps
        | Self::Pvcs
        | Self::Storage
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn test_current_view_default() {
    assert_eq!(CurrentView::default(), CurrentView::Dashboard);
  }

  #[test]
  fn test_current_view_equality() {
    assert_eq!(CurrentView::Containers, CurrentView::Containers);
    assert_ne!(CurrentView::Containers, CurrentView::Images);
    assert_ne!(CurrentView::Pods, CurrentView::Services);
  }

  #[test]
  fn test_current_view_all_variants() {
    // Ensure all views can be created
    let views = vec![
      CurrentView::Dashboard,
      CurrentView::Containers,
      CurrentView::Compose,
      CurrentView::Volumes,
      CurrentView::Images,
      CurrentView::Builds,
      CurrentView::Networks,
      CurrentView::Cluster,
      CurrentView::Workloads,
      CurrentView::Config,
      CurrentView::Pods,
      CurrentView::Networking,
      CurrentView::Services,
      CurrentView::Ingresses,
      CurrentView::Forwards,
      CurrentView::Releases,
      CurrentView::Deployments,
      CurrentView::StatefulSets,
      CurrentView::DaemonSets,
      CurrentView::Jobs,
      CurrentView::CronJobs,
      CurrentView::Secrets,
      CurrentView::ConfigMaps,
      CurrentView::Pvcs,
      CurrentView::Storage,
      CurrentView::Machines,
      CurrentView::CleanUp,
      CurrentView::Models,
      CurrentView::ActivityMonitor,
      CurrentView::Logs,
      CurrentView::Settings,
    ];
    assert_eq!(views.len(), 31);
  }
}
