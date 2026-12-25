use dockside_core::kubernetes::K8sKind;
use gpui_kit::App;

use super::{
  refresh_configmaps, refresh_cronjobs, refresh_daemonsets, refresh_deployments, refresh_ingresses, refresh_jobs,
  refresh_pods, refresh_pvcs, refresh_secrets, refresh_services, refresh_statefulsets,
};

/// List objects of `kind` again.
pub fn refresh_kind(kind: K8sKind, cx: &mut App) {
  match kind {
    K8sKind::Pod => refresh_pods(cx),
    K8sKind::Deployment => refresh_deployments(cx),
    K8sKind::StatefulSet => refresh_statefulsets(cx),
    K8sKind::DaemonSet => refresh_daemonsets(cx),
    K8sKind::Job => refresh_jobs(cx),
    K8sKind::CronJob => refresh_cronjobs(cx),
    K8sKind::Service => refresh_services(cx),
    K8sKind::Ingress => refresh_ingresses(cx),
    K8sKind::Pvc => refresh_pvcs(cx),
    K8sKind::Secret => refresh_secrets(cx),
    K8sKind::ConfigMap => refresh_configmaps(cx),
  }
}

/// List every namespaced object again, after the cluster or namespace changed.
pub fn refresh_all_kinds(cx: &mut App) {
  for kind in K8sKind::ALL {
    refresh_kind(kind, cx);
  }
}
