use dockside_core::kubernetes::{
  ConfigMapInfo, CronJobInfo, DaemonSetInfo, IngressInfo, JobInfo, K8sKind, PvcInfo, SecretInfo, StatefulSetInfo,
};
use gpui_kit::App;

use super::{refresh_deployments, refresh_objects, refresh_pods, refresh_services};

/// List objects of `kind` again.
pub fn refresh_kind(kind: K8sKind, cx: &mut App) {
  match kind {
    K8sKind::Pod => refresh_pods(cx),
    K8sKind::Deployment => refresh_deployments(cx),
    K8sKind::StatefulSet => refresh_objects::<StatefulSetInfo>(cx),
    K8sKind::DaemonSet => refresh_objects::<DaemonSetInfo>(cx),
    K8sKind::Job => refresh_objects::<JobInfo>(cx),
    K8sKind::CronJob => refresh_objects::<CronJobInfo>(cx),
    K8sKind::Service => refresh_services(cx),
    K8sKind::Ingress => refresh_objects::<IngressInfo>(cx),
    K8sKind::Pvc => refresh_objects::<PvcInfo>(cx),
    K8sKind::Secret => refresh_objects::<SecretInfo>(cx),
    K8sKind::ConfigMap => refresh_objects::<ConfigMapInfo>(cx),
  }
}

/// List every namespaced object again, after the cluster or namespace changed.
pub fn refresh_all_kinds(cx: &mut App) {
  for kind in K8sKind::ALL {
    refresh_kind(kind, cx);
  }
}
