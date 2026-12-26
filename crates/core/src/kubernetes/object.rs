use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Debug, Display};

use anyhow::{Context, Result};
use k8s_openapi::NamespaceResourceScope;
use k8s_openapi::api::{apps::v1 as apps, batch::v1 as batch, core::v1 as core, networking::v1 as networking};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use k8s_openapi::jiff::Timestamp;
use kube::api::{DeleteParams, ListParams, PostParams};
use kube::core::{Selector, SelectorExt};
use kube::{Api, Resource};
use serde::{Serialize, de::DeserializeOwned};

use super::{
  ConfigMapInfo, CronJobInfo, DaemonSetInfo, DeploymentInfo, IngressInfo, JobInfo, K8sKind, KubeClient, PodInfo,
  PvcInfo, SecretInfo, ServiceInfo, StatefulSetInfo,
};

/// Time since creation. Displays the current age each time it is formatted,
/// so a row left on screen does not go stale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Age(Option<Timestamp>);

impl Age {
  /// The age of something created this many seconds after the epoch.
  pub fn since_unix(created: Option<i64>) -> Self {
    Self(created.and_then(|seconds| Timestamp::from_second(seconds).ok()))
  }

  pub fn since(created: Option<Timestamp>) -> Self {
    Self(created)
  }

  /// Seconds since creation, for sorting. Unknown ages sort first.
  pub fn seconds(self) -> i64 {
    self.seconds_at(Timestamp::now()).unwrap_or(-1)
  }

  fn seconds_at(self, now: Timestamp) -> Option<i64> {
    Some((now.as_second() - self.0?.as_second()).max(0))
  }

  fn at(self, now: Timestamp) -> String {
    let Some(seconds) = self.seconds_at(now) else {
      return "Unknown".into();
    };
    match seconds {
      s if s >= 2 * 365 * 86_400 => format!("{}y", s / (365 * 86_400)),
      s if s >= 86_400 => format!("{}d", s / 86_400),
      s if s >= 3_600 => format!("{}h", s / 3_600),
      s if s >= 60 => format!("{}m", s / 60),
      s => format!("{s}s"),
    }
  }
}

impl Display for Age {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.at(Timestamp::now()))
  }
}

/// Which pods a workload owns.
#[derive(Debug, Clone, Default)]
pub struct PodSelector(Option<Selector>);

impl PodSelector {
  pub(super) fn new(selector: Option<&LabelSelector>) -> Self {
    Self(selector.and_then(|s| Selector::try_from(s.clone()).ok()))
  }

  /// Select pods carrying all of `labels`, as a service does.
  pub(super) fn matching(labels: &BTreeMap<String, String>) -> Self {
    Self((!labels.is_empty()).then(|| labels.clone().into_iter().collect()))
  }

  pub(super) fn as_selector(&self) -> Option<&Selector> {
    self.0.as_ref().filter(|selector| !selector.selects_all())
  }

  /// A workload without a selector owns no pods, unlike an empty Kubernetes
  /// selector, which matches everything.
  pub fn selects(&self, labels: &HashMap<String, String>) -> bool {
    self.0.as_ref().is_some_and(|selector| {
      let labels: BTreeMap<String, String> = labels.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
      !selector.selects_all() && selector.matches(&labels)
    })
  }
}

/// A namespaced object as Dockside shows it, and the API type it comes from.
pub trait ClusterObject: Clone + Send + Sync + 'static {
  type Api: Resource<Scope = NamespaceResourceScope, DynamicType = ()>
    + Clone
    + Debug
    + Serialize
    + DeserializeOwned
    + Send
    + Sync
    + 'static;
  const KIND: K8sKind;

  fn from_api(object: &Self::Api) -> Self;
  fn name(&self) -> &str;
  fn namespace(&self) -> &str;
  fn labels(&self) -> &HashMap<String, String>;
  fn age(&self) -> Age;
}

macro_rules! cluster_object {
  ($($info:ty, $api:ty, $kind:ident, $from:ident;)*) => {$(
    impl ClusterObject for $info {
      type Api = $api;
      const KIND: K8sKind = K8sKind::$kind;

      fn from_api(object: &$api) -> Self {
        Self::$from(object)
      }
      fn name(&self) -> &str {
        &self.name
      }
      fn namespace(&self) -> &str {
        &self.namespace
      }
      fn labels(&self) -> &HashMap<String, String> {
        &self.labels
      }
      fn age(&self) -> Age {
        self.age
      }
    }
  )*};
}

cluster_object! {
  PodInfo, core::Pod, Pod, from_pod;
  DeploymentInfo, apps::Deployment, Deployment, from_deployment;
  StatefulSetInfo, apps::StatefulSet, StatefulSet, from_statefulset;
  DaemonSetInfo, apps::DaemonSet, DaemonSet, from_daemonset;
  JobInfo, batch::Job, Job, from_job;
  CronJobInfo, batch::CronJob, CronJob, from_cronjob;
  ServiceInfo, core::Service, Service, from_service;
  IngressInfo, networking::Ingress, Ingress, from_ingress;
  PvcInfo, core::PersistentVolumeClaim, Pvc, from_pvc;
  SecretInfo, core::Secret, Secret, from_secret;
  ConfigMapInfo, core::ConfigMap, ConfigMap, from_configmap;
}

impl KubeClient {
  fn api<T: ClusterObject>(&self, namespace: &str) -> Api<T::Api> {
    Api::namespaced(self.client.clone(), namespace)
  }

  /// List objects in `namespace`, or in every namespace.
  pub async fn list_objects<T: ClusterObject>(&self, namespace: Option<&str>) -> Result<Vec<T>> {
    let api: Api<T::Api> = match namespace {
      Some(namespace) => self.api::<T>(namespace),
      None => Api::all(self.client.clone()),
    };
    let objects = api
      .list(&ListParams::default())
      .await
      .with_context(|| format!("listing {}s", T::KIND.noun()))?;
    Ok(objects.items.iter().map(T::from_api).collect())
  }

  pub async fn delete_object<T: ClusterObject>(&self, name: &str, namespace: &str) -> Result<()> {
    self
      .api::<T>(namespace)
      .delete(name, &DeleteParams::default())
      .await
      .with_context(|| format!("deleting {} {namespace}/{name}", T::KIND.noun()))?;
    Ok(())
  }

  pub async fn object_yaml<T: ClusterObject>(&self, name: &str, namespace: &str) -> Result<String> {
    let mut object = self
      .api::<T>(namespace)
      .get(name)
      .await
      .with_context(|| format!("reading {} {namespace}/{name}", T::KIND.noun()))?;
    // Bookkeeping that buries the parts people edit.
    object.meta_mut().managed_fields = None;
    crate::yaml::to_string(&object)
  }

  /// Replace an object with edited YAML. The server rejects the change if the
  /// object was modified after the YAML was read.
  pub async fn apply_object_yaml<T: ClusterObject>(&self, name: &str, namespace: &str, yaml: &str) -> Result<()> {
    let mut object: T::Api = crate::yaml::from_str(yaml).context("reading the edited YAML")?;
    object.meta_mut().name = Some(name.to_string());
    object.meta_mut().namespace = Some(namespace.to_string());
    self
      .api::<T>(namespace)
      .replace(name, &PostParams::default(), &object)
      .await
      .with_context(|| format!("applying {} {namespace}/{name}", T::KIND.noun()))?;
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn labels(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect()
  }

  #[test]
  fn age_uses_the_largest_whole_unit() {
    let now = Timestamp::from_second(100_000_000).unwrap();
    let age = |seconds: i64| Age::since(Timestamp::from_second(100_000_000 - seconds).ok()).at(now);
    assert_eq!(age(5), "5s");
    assert_eq!(age(150), "2m");
    assert_eq!(age(7_200), "2h");
    assert_eq!(age(3 * 86_400), "3d");
    assert_eq!(age(700 * 86_400), "700d");
    assert_eq!(age(1_100 * 86_400), "3y");
    assert_eq!(age(-10), "0s");
    assert_eq!(Age::default().at(now), "Unknown");
  }

  #[test]
  fn a_shared_label_is_not_ownership() {
    let selector = PodSelector::new(Some(&LabelSelector {
      match_labels: Some(BTreeMap::from([("app".into(), "web".into())])),
      ..LabelSelector::default()
    }));
    let helm = ("app.kubernetes.io/managed-by", "Helm");
    assert!(selector.selects(&labels(&[("app", "web"), helm])));
    assert!(!selector.selects(&labels(&[("app", "db"), helm])));
  }

  #[test]
  fn no_selector_selects_nothing() {
    assert!(!PodSelector::default().selects(&labels(&[("app", "web")])));
    assert!(!PodSelector::new(Some(&LabelSelector::default())).selects(&labels(&[("app", "web")])));
  }
}
