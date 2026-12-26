use dockside_core::kubernetes::{
  ConfigMapInfo, CronJobInfo, DaemonSetInfo, DeploymentInfo, IngressInfo, JobInfo, K8sKind, PodInfo, PvcInfo,
  SecretInfo, ServiceInfo, StatefulSetInfo,
};
use gpui_kit::App;

use super::refresh_objects;

/// List objects of `kind` again.
pub fn refresh_kind(kind: K8sKind, cx: &mut App) {
  match kind {
    K8sKind::Pod => refresh_objects::<PodInfo>(cx),
    K8sKind::Deployment => refresh_objects::<DeploymentInfo>(cx),
    K8sKind::StatefulSet => refresh_objects::<StatefulSetInfo>(cx),
    K8sKind::DaemonSet => refresh_objects::<DaemonSetInfo>(cx),
    K8sKind::Job => refresh_objects::<JobInfo>(cx),
    K8sKind::CronJob => refresh_objects::<CronJobInfo>(cx),
    K8sKind::Service => refresh_objects::<ServiceInfo>(cx),
    K8sKind::Ingress => refresh_objects::<IngressInfo>(cx),
    K8sKind::Pvc => refresh_objects::<PvcInfo>(cx),
    K8sKind::Secret => {
      refresh_objects::<SecretInfo>(cx);
      super::helm::refresh_known_releases(cx);
    }
    K8sKind::ConfigMap => refresh_objects::<ConfigMapInfo>(cx),
  }
}

/// List every namespaced object again, after the cluster or namespace changed.
pub fn refresh_all_kinds(cx: &mut App) {
  for kind in K8sKind::ALL {
    refresh_kind(kind, cx);
  }
}
