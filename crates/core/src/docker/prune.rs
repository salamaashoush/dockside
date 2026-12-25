use anyhow::Result;
use bollard::query_parameters::{
  PruneBuildOptionsBuilder, PruneContainersOptions, PruneImagesOptions, PruneNetworksOptions, PruneVolumesOptions,
};
use serde::{Deserialize, Serialize};

use super::DockerClient;

/// Result of a prune operation
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PruneResult {
  // Docker
  pub containers_deleted: Vec<String>,
  pub images_deleted: Vec<String>,
  pub volumes_deleted: Vec<String>,
  pub networks_deleted: Vec<String>,
  pub build_cache_deleted: Vec<String>,
  pub space_reclaimed: u64,
  // Kubernetes
  pub pods_deleted: Vec<String>,
  pub deployments_deleted: Vec<String>,
  pub services_deleted: Vec<String>,
  /// What could not be removed, and why.
  pub failures: Vec<String>,
}

impl PruneResult {
  /// Add the outcome of pruning one kind of resource.
  pub fn merge(&mut self, what: &str, outcome: Result<Self>) {
    match outcome {
      Ok(other) => {
        self.containers_deleted.extend(other.containers_deleted);
        self.images_deleted.extend(other.images_deleted);
        self.volumes_deleted.extend(other.volumes_deleted);
        self.networks_deleted.extend(other.networks_deleted);
        self.build_cache_deleted.extend(other.build_cache_deleted);
        self.space_reclaimed += other.space_reclaimed;
      }
      Err(err) => self.failures.push(format!("{what}: {err:#}")),
    }
  }

  /// One line for a notification, such as `Removed 1 volume, 512 B reclaimed`.
  pub fn summary(&self) -> String {
    let counts = [
      (self.containers_deleted.len(), "container", "containers"),
      (self.images_deleted.len(), "image", "images"),
      (self.volumes_deleted.len(), "volume", "volumes"),
      (self.networks_deleted.len(), "network", "networks"),
      (
        self.build_cache_deleted.len(),
        "build cache entry",
        "build cache entries",
      ),
      (self.pods_deleted.len(), "pod", "pods"),
      (self.deployments_deleted.len(), "deployment", "deployments"),
      (self.services_deleted.len(), "service", "services"),
    ];
    let parts: Vec<String> = counts
      .into_iter()
      .filter(|(count, ..)| *count > 0)
      .map(|(count, one, many)| format!("{count} {}", if count == 1 { one } else { many }))
      .collect();
    if parts.is_empty() {
      return "Nothing to prune".into();
    }
    let removed = format!("Removed {}", parts.join(", "));
    if self.space_reclaimed == 0 {
      return removed;
    }
    format!("{removed}, {} reclaimed", self.display_space_reclaimed())
  }

  pub fn display_space_reclaimed(&self) -> String {
    bytesize::ByteSize(self.space_reclaimed).to_string()
  }

  pub fn total_items_deleted(&self) -> usize {
    self.containers_deleted.len()
      + self.images_deleted.len()
      + self.volumes_deleted.len()
      + self.networks_deleted.len()
      + self.build_cache_deleted.len()
      + self.pods_deleted.len()
      + self.deployments_deleted.len()
      + self.services_deleted.len()
  }

  pub fn is_empty(&self) -> bool {
    self.total_items_deleted() == 0
  }
}

impl DockerClient {
  /// Prune stopped containers
  pub async fn prune_containers(&self) -> Result<PruneResult> {
    let docker = self.client()?;

    let options = PruneContainersOptions::default();
    let response = docker.prune_containers(Some(options)).await?;

    Ok(PruneResult {
      containers_deleted: response.containers_deleted.unwrap_or_default(),
      space_reclaimed: u64::try_from(response.space_reclaimed.unwrap_or(0)).unwrap_or(0),
      ..Default::default()
    })
  }

  /// Prune unused images
  pub async fn prune_images(&self, dangling_only: bool) -> Result<PruneResult> {
    use std::collections::HashMap;
    let docker = self.client()?;

    // Docker API: dangling=true removes only untagged images
    //             dangling=false removes ALL unused images (like docker image prune -a)
    //             No filter defaults to dangling=true
    let mut filters = HashMap::new();
    filters.insert(
      "dangling".to_string(),
      vec![if dangling_only { "true" } else { "false" }.to_string()],
    );

    let options = PruneImagesOptions { filters: Some(filters) };

    let response = docker.prune_images(Some(options)).await?;

    let images_deleted = response
      .images_deleted
      .unwrap_or_default()
      .into_iter()
      .filter_map(|item| item.untagged.or(item.deleted))
      .collect();

    Ok(PruneResult {
      images_deleted,
      space_reclaimed: u64::try_from(response.space_reclaimed.unwrap_or(0)).unwrap_or(0),
      ..Default::default()
    })
  }

  /// Prune unused volumes
  pub async fn prune_volumes(&self) -> Result<PruneResult> {
    let docker = self.client()?;

    let options = PruneVolumesOptions::default();
    let response = docker.prune_volumes(Some(options)).await?;

    Ok(PruneResult {
      volumes_deleted: response.volumes_deleted.unwrap_or_default(),
      space_reclaimed: u64::try_from(response.space_reclaimed.unwrap_or(0)).unwrap_or(0),
      ..Default::default()
    })
  }

  /// Prune unused networks
  pub async fn prune_networks(&self) -> Result<PruneResult> {
    let docker = self.client()?;

    let options = PruneNetworksOptions::default();
    let response = docker.prune_networks(Some(options)).await?;

    Ok(PruneResult {
      networks_deleted: response.networks_deleted.unwrap_or_default(),
      ..Default::default()
    })
  }

  /// Prune the `BuildKit` build cache. `all = true` removes every cache
  /// entry; `all = false` removes only unused entries (Docker's default).
  pub async fn prune_build_cache(&self, all: bool) -> Result<PruneResult> {
    let docker = self.client()?;

    let options = PruneBuildOptionsBuilder::default().all(all).build();
    let response = docker.prune_build(Some(options)).await?;

    Ok(PruneResult {
      build_cache_deleted: response.caches_deleted.unwrap_or_default(),
      space_reclaimed: u64::try_from(response.space_reclaimed.unwrap_or(0)).unwrap_or(0),
      ..Default::default()
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn test_prune_result_default() {
    let result = PruneResult::default();
    assert_eq!(result.containers_deleted, Vec::<String>::new());
    assert_eq!(result.images_deleted, Vec::<String>::new());
    assert_eq!(result.volumes_deleted, Vec::<String>::new());
    assert_eq!(result.networks_deleted, Vec::<String>::new());
    assert_eq!(result.pods_deleted, Vec::<String>::new());
    assert_eq!(result.deployments_deleted, Vec::<String>::new());
    assert_eq!(result.services_deleted, Vec::<String>::new());
    assert_eq!(result.space_reclaimed, 0);
  }

  #[test]
  fn test_prune_result_display_space_reclaimed() {
    let result = PruneResult {
      space_reclaimed: 1024 * 1024 * 500, // 500 MiB
      ..Default::default()
    };
    assert_eq!(result.display_space_reclaimed(), "500.0 MiB");

    let small = PruneResult {
      space_reclaimed: 1024, // 1 KiB
      ..Default::default()
    };
    assert_eq!(small.display_space_reclaimed(), "1.0 KiB");

    let zero = PruneResult::default();
    assert_eq!(zero.display_space_reclaimed(), "0 B");
  }

  #[test]
  fn test_prune_result_total_items_deleted() {
    let result = PruneResult {
      containers_deleted: vec!["c1".to_string(), "c2".to_string()],
      images_deleted: vec!["i1".to_string()],
      volumes_deleted: vec!["v1".to_string(), "v2".to_string(), "v3".to_string()],
      networks_deleted: vec!["n1".to_string()],
      build_cache_deleted: vec![],
      pods_deleted: vec!["p1".to_string()],
      deployments_deleted: vec![],
      services_deleted: vec!["s1".to_string(), "s2".to_string()],
      failures: vec![],
      space_reclaimed: 0,
    };
    assert_eq!(result.total_items_deleted(), 10);
  }

  #[test]
  fn test_prune_result_is_empty() {
    let empty = PruneResult::default();
    assert!(empty.is_empty());

    let with_containers = PruneResult {
      containers_deleted: vec!["c1".to_string()],
      ..Default::default()
    };
    assert!(!with_containers.is_empty());

    let with_build_cache = PruneResult {
      build_cache_deleted: vec!["bc1".to_string(), "bc2".to_string()],
      space_reclaimed: 4096,
      ..Default::default()
    };
    assert!(!with_build_cache.is_empty());
    assert_eq!(with_build_cache.total_items_deleted(), 2);
    assert_eq!(with_build_cache.display_space_reclaimed(), "4.0 KiB");

    let with_images = PruneResult {
      images_deleted: vec!["i1".to_string()],
      ..Default::default()
    };
    assert!(!with_images.is_empty());

    let with_k8s = PruneResult {
      pods_deleted: vec!["pod1".to_string()],
      ..Default::default()
    };
    assert!(!with_k8s.is_empty());
  }

  #[test]
  fn summary_counts_only_what_was_removed() {
    assert_eq!(PruneResult::default().summary(), "Nothing to prune");
    let result = PruneResult {
      volumes_deleted: vec!["a".into()],
      networks_deleted: vec!["b".into(), "c".into()],
      ..PruneResult::default()
    };
    assert_eq!(result.summary(), "Removed 1 volume, 2 networks");
  }

  #[test]
  fn a_failed_kind_is_reported_and_keeps_the_rest() {
    let mut result = PruneResult::default();
    result.merge(
      "images",
      Ok(PruneResult {
        images_deleted: vec!["img".into()],
        ..PruneResult::default()
      }),
    );
    result.merge("volumes", Err(anyhow::anyhow!("engine is busy")));
    assert_eq!(result.images_deleted, ["img"]);
    assert_eq!(result.failures, ["volumes: engine is busy"]);
  }
}
