use std::fmt::Debug;

use futures::StreamExt;
use futures::stream::{BoxStream, SelectAll};
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, StatefulSet};
use k8s_openapi::api::batch::v1::{CronJob, Job};
use k8s_openapi::api::core::v1::{ConfigMap, Namespace, Node, PersistentVolumeClaim, Pod, Secret, Service};
use k8s_openapi::api::networking::v1::Ingress;
use kube::core::PartialObjectMeta;
use kube::runtime::{WatchStreamExt, watcher};
use kube::{Api, Resource};

use super::KubeClient;

/// Namespaced objects that Dockside lists, inspects and edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum K8sKind {
  Pod,
  Deployment,
  StatefulSet,
  DaemonSet,
  Job,
  CronJob,
  Service,
  Ingress,
  Pvc,
  Secret,
  ConfigMap,
}

impl K8sKind {
  pub const ALL: [Self; 11] = [
    Self::Pod,
    Self::Deployment,
    Self::StatefulSet,
    Self::DaemonSet,
    Self::Job,
    Self::CronJob,
    Self::Service,
    Self::Ingress,
    Self::Pvc,
    Self::Secret,
    Self::ConfigMap,
  ];

  /// How the kind reads in a sentence.
  pub fn noun(self) -> &'static str {
    match self {
      Self::Pod => "pod",
      Self::Deployment => "deployment",
      Self::StatefulSet => "stateful set",
      Self::DaemonSet => "daemon set",
      Self::Job => "job",
      Self::CronJob => "cron job",
      Self::Service => "service",
      Self::Ingress => "ingress",
      Self::Pvc => "volume claim",
      Self::Secret => "secret",
      Self::ConfigMap => "config map",
    }
  }

  /// The `kind` field of the API object, as events refer to it.
  pub fn api_name(self) -> &'static str {
    match self {
      Self::Pod => "Pod",
      Self::Deployment => "Deployment",
      Self::StatefulSet => "StatefulSet",
      Self::DaemonSet => "DaemonSet",
      Self::Job => "Job",
      Self::CronJob => "CronJob",
      Self::Service => "Service",
      Self::Ingress => "Ingress",
      Self::Pvc => "PersistentVolumeClaim",
      Self::Secret => "Secret",
      Self::ConfigMap => "ConfigMap",
    }
  }
}

/// Something in the cluster changed and should be listed again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClusterChange {
  Objects(K8sKind),
  Nodes,
  Namespaces,
}

impl KubeClient {
  /// Report changes until dropped. Lost connections are retried with backoff,
  /// and every (re)connection reports a change, because objects may have
  /// changed while nobody was watching.
  pub async fn watch(&self, mut on_change: impl FnMut(ClusterChange)) {
    let mut changes = SelectAll::new();
    changes.push(self.changes::<Pod>(ClusterChange::Objects(K8sKind::Pod)));
    changes.push(self.changes::<Deployment>(ClusterChange::Objects(K8sKind::Deployment)));
    changes.push(self.changes::<StatefulSet>(ClusterChange::Objects(K8sKind::StatefulSet)));
    changes.push(self.changes::<DaemonSet>(ClusterChange::Objects(K8sKind::DaemonSet)));
    changes.push(self.changes::<Job>(ClusterChange::Objects(K8sKind::Job)));
    changes.push(self.changes::<CronJob>(ClusterChange::Objects(K8sKind::CronJob)));
    changes.push(self.changes::<Service>(ClusterChange::Objects(K8sKind::Service)));
    changes.push(self.changes::<Ingress>(ClusterChange::Objects(K8sKind::Ingress)));
    changes.push(self.changes::<PersistentVolumeClaim>(ClusterChange::Objects(K8sKind::Pvc)));
    changes.push(self.changes::<Secret>(ClusterChange::Objects(K8sKind::Secret)));
    changes.push(self.changes::<ConfigMap>(ClusterChange::Objects(K8sKind::ConfigMap)));
    changes.push(self.changes::<Node>(ClusterChange::Nodes));
    changes.push(self.changes::<Namespace>(ClusterChange::Namespaces));
    while let Some(change) = changes.next().await {
      on_change(change);
    }
  }

  fn changes<K>(&self, change: ClusterChange) -> BoxStream<'static, ClusterChange>
  where
    K: Resource<DynamicType = ()> + Clone + Debug + Send + 'static,
  {
    // Metadata is enough to know that something changed, and keeps secret
    // values and large specs off the wire.
    let api = Api::<PartialObjectMeta<K>>::all(self.client.clone());
    watcher(api, watcher::Config::default())
      .default_backoff()
      .filter_map(move |event| async move {
        match event {
          Ok(watcher::Event::Apply(_) | watcher::Event::Delete(_) | watcher::Event::InitDone) => Some(change),
          Ok(watcher::Event::Init | watcher::Event::InitApply(_)) => None,
          Err(err) => {
            tracing::debug!("watching {change:?}: {err}");
            None
          }
        }
      })
      .boxed()
  }
}
