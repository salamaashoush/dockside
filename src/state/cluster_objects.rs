//! Where each kind of Kubernetes object lives in [`DockerState`], and how the
//! rest of the app refers to one.

use dockside_core::kubernetes::{
  ClusterObject, ConfigMapInfo, CronJobInfo, DaemonSetInfo, DeploymentInfo, IngressInfo, JobInfo, K8sKind, PodInfo,
  PvcInfo, SecretInfo, ServiceInfo, StatefulSetInfo,
};

use super::{CurrentView, DockerState, FavoriteRef, LoadState, Selection};

/// Which part of a resource's details to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DetailTab {
  #[default]
  Info,
  Logs,
  Terminal,
  Files,
  Describe,
  Data,
  Labels,
  Taints,
  Pods,
  Jobs,
  Stats,
  Processes,
  Inspect,
  Containers,
  Services,
  Layers,
  Vulnerabilities,
  Yaml,
  /// What a Helm release was given.
  Values,
  /// What a Helm release put into the cluster.
  Manifest,
  Events,
  Chat,
  Api,
}

impl DetailTab {
  pub fn label(self) -> &'static str {
    match self {
      Self::Info => "Info",
      Self::Logs => "Logs",
      Self::Terminal => "Terminal",
      Self::Files => "Files",
      Self::Describe => "Describe",
      Self::Data => "Data",
      Self::Labels => "Labels",
      Self::Taints => "Taints",
      Self::Pods => "Pods",
      Self::Jobs => "Jobs",
      Self::Stats => "Stats",
      Self::Processes => "Processes",
      Self::Inspect => "Inspect",
      Self::Containers => "Containers",
      Self::Services => "Services",
      Self::Layers => "Layers",
      Self::Vulnerabilities => "Vulnerabilities",
      Self::Yaml => "YAML",
      Self::Values => "Values",
      Self::Manifest => "Manifest",
      Self::Events => "Events",
      Self::Chat => "Chat",
      Self::Api => "API",
    }
  }
}

pub trait StoredObject: ClusterObject {
  fn stored(state: &DockerState) -> (&Vec<Self>, &LoadState);
  fn stored_mut(state: &mut DockerState) -> (&mut Vec<Self>, &mut LoadState);
}

macro_rules! stored_object {
  ($($info:ty, $items:ident, $load:ident;)*) => {$(
    impl StoredObject for $info {
      fn stored(state: &DockerState) -> (&Vec<Self>, &LoadState) {
        (&state.$items, &state.$load)
      }
      fn stored_mut(state: &mut DockerState) -> (&mut Vec<Self>, &mut LoadState) {
        (&mut state.$items, &mut state.$load)
      }
    }
  )*};
}

stored_object! {
  PodInfo, pods, pods_state;
  DeploymentInfo, deployments, deployments_state;
  StatefulSetInfo, statefulsets, statefulsets_state;
  DaemonSetInfo, daemonsets, daemonsets_state;
  JobInfo, jobs, jobs_state;
  CronJobInfo, cronjobs, cronjobs_state;
  ServiceInfo, services, services_state;
  IngressInfo, ingresses, ingresses_state;
  PvcInfo, pvcs, pvcs_state;
  SecretInfo, secrets, secrets_state;
  ConfigMapInfo, configmaps, configmaps_state;
}

/// A reference to one namespaced object.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjectRef {
  pub kind: K8sKind,
  pub name: String,
  pub namespace: String,
}

macro_rules! object_variants {
  ($($kind:ident, $view:ident;)*) => {
    impl ObjectRef {
      pub fn of<T: ClusterObject>(object: &T) -> Self {
        Self {
          kind: T::KIND,
          name: object.name().to_string(),
          namespace: object.namespace().to_string(),
        }
      }

      /// Identifies the object among everything Dockside shows.
      pub fn key(&self) -> String {
        format!("{:?}/{}/{}", self.kind, self.namespace, self.name)
      }

      pub fn view(&self) -> CurrentView {
        match self.kind {
          $(K8sKind::$kind => CurrentView::$view,)*
        }
      }

      pub fn selection(&self) -> Selection {
        let (name, namespace) = (self.name.clone(), self.namespace.clone());
        match self.kind {
          $(K8sKind::$kind => Selection::$kind { name, namespace },)*
        }
      }

      pub fn favorite(&self) -> FavoriteRef {
        let (name, namespace) = (self.name.clone(), self.namespace.clone());
        match self.kind {
          $(K8sKind::$kind => FavoriteRef::$kind { name, namespace },)*
        }
      }

      pub fn from_selection(selection: &Selection) -> Option<Self> {
        match selection {
          $(Selection::$kind { name, namespace } => Some(Self {
            kind: K8sKind::$kind,
            name: name.clone(),
            namespace: namespace.clone(),
          }),)*
          _ => None,
        }
      }

      pub fn from_favorite(favorite: &FavoriteRef) -> Option<Self> {
        match favorite {
          $(FavoriteRef::$kind { name, namespace } => Some(Self {
            kind: K8sKind::$kind,
            name: name.clone(),
            namespace: namespace.clone(),
          }),)*
          _ => None,
        }
      }
    }
  };
}

object_variants! {
  Pod, Pods;
  Deployment, Deployments;
  StatefulSet, StatefulSets;
  DaemonSet, DaemonSets;
  Job, Jobs;
  CronJob, CronJobs;
  Service, Services;
  Ingress, Ingresses;
  Pvc, Pvcs;
  Secret, Secrets;
  ConfigMap, ConfigMaps;
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn tab_labels() {
    assert_eq!(DetailTab::Info.label(), "Info");
    assert_eq!(DetailTab::Logs.label(), "Logs");
    assert_eq!(DetailTab::Terminal.label(), "Terminal");
    assert_eq!(DetailTab::Describe.label(), "Describe");
    assert_eq!(DetailTab::Stats.label(), "Stats");
    assert_eq!(DetailTab::Processes.label(), "Processes");
    assert_eq!(DetailTab::Files.label(), "Files");
    assert_eq!(DetailTab::Inspect.label(), "Inspect");
    assert_eq!(DetailTab::Yaml.label(), "YAML");
    assert_eq!(DetailTab::default(), DetailTab::Info);
  }

  #[test]
  fn references_survive_selection_and_favorites() {
    for kind in K8sKind::ALL {
      let object = ObjectRef {
        kind,
        name: "web".into(),
        namespace: "shop".into(),
      };
      assert_eq!(ObjectRef::from_selection(&object.selection()).as_ref(), Some(&object));
      assert_eq!(ObjectRef::from_favorite(&object.favorite()).as_ref(), Some(&object));
    }
    assert_eq!(ObjectRef::from_selection(&Selection::None), None);
  }
}
