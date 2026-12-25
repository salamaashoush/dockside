//! View and tab navigation functions

use gpui_kit::App;

use crate::state::{
  ContainerDetailTab, CurrentView, DeploymentDetailTab, MachineDetailTab, PodDetailTab, Selection, ServiceDetailTab,
  StateChanged, docker_state, settings_state,
};
use dockside_core::colima::MachineId;

/// Set the current view
pub fn set_view(view: CurrentView, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(view);
    cx.emit(StateChanged::ViewChanged);
  });

  settings_state(cx).update(cx, |state, _| {
    if state.settings.last_view != view {
      state.settings.last_view = view;
      if let Err(e) = state.settings.save() {
        tracing::warn!("Failed to persist last view: {e}");
      }
    }
  });
}

/// Switch to Containers with `id` selected so its detail pane opens.
pub fn open_container(id: &str, cx: &mut App) {
  let state = docker_state(cx);
  let info = state.read(cx).containers.iter().find(|c| c.id == id).cloned();
  state.update(cx, |s, cx| {
    s.set_view(CurrentView::Containers);
    if let Some(c) = info {
      s.set_selection(Selection::Container(c));
    }
    cx.emit(StateChanged::ViewChanged);
    cx.emit(StateChanged::SelectionChanged);
  });
}

/// Reopen the view that was showing when the app last closed, unless its
/// feature has since been turned off.
pub fn restore_last_view(cx: &mut App) {
  let settings = &settings_state(cx).read(cx).settings;
  let view = settings.last_view;
  if view.is_kubernetes() && !settings.kubernetes_enabled {
    return;
  }
  if view == CurrentView::Models && !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    return;
  }
  docker_state(cx).update(cx, |state, cx| {
    state.set_view(view);
    cx.emit(StateChanged::ViewChanged);
  });
}

// ==================== Container Tab Navigation ====================

/// Open a container's terminal tab
pub fn open_container_terminal(id: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::ContainerTabRequest {
      container_id: id,
      tab: ContainerDetailTab::Terminal,
    });
  });
}

/// Open a container's logs tab
pub fn open_container_logs(id: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::ContainerTabRequest {
      container_id: id,
      tab: ContainerDetailTab::Logs,
    });
  });
}

/// Open a container's inspect tab
pub fn open_container_inspect(id: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::ContainerTabRequest {
      container_id: id,
      tab: ContainerDetailTab::Inspect,
    });
  });
}

/// Open a container's files tab
pub fn open_container_files(id: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::ContainerTabRequest {
      container_id: id,
      tab: ContainerDetailTab::Files,
    });
  });
}

// ==================== Machine Tab Navigation ====================

/// Open a machine's terminal tab (Colima VMs only - Host doesn't support terminal)
pub fn open_machine_terminal(machine_id: MachineId, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::MachineTabRequest {
      machine_id,
      tab: MachineDetailTab::Terminal,
    });
  });
}

/// Open a machine's files tab (Colima VMs only - Host doesn't support file browsing)
pub fn open_machine_files(machine_id: MachineId, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::MachineTabRequest {
      machine_id,
      tab: MachineDetailTab::Files,
    });
  });
}

// ==================== Pod Tab Navigation ====================

/// Open a pod's info tab
pub fn open_pod_info(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(CurrentView::Pods);
    cx.emit(StateChanged::ViewChanged);
    cx.emit(StateChanged::PodTabRequest {
      pod_name: name,
      namespace,
      tab: PodDetailTab::Info,
    });
  });
}

/// Open a pod's terminal tab
pub fn open_pod_terminal(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::PodTabRequest {
      pod_name: name,
      namespace,
      tab: PodDetailTab::Terminal,
    });
  });
}

/// Open a pod's logs tab
pub fn open_pod_logs(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::PodTabRequest {
      pod_name: name,
      namespace,
      tab: PodDetailTab::Logs,
    });
  });
}

/// Open a pod's describe tab
pub fn open_pod_describe(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::PodTabRequest {
      pod_name: name,
      namespace,
      tab: PodDetailTab::Describe,
    });
  });
}

/// Open a pod's YAML tab
pub fn open_pod_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::PodTabRequest {
      pod_name: name,
      namespace,
      tab: PodDetailTab::Yaml,
    });
  });
}

// ==================== Service Tab Navigation ====================

/// Open service with YAML tab selected
pub fn open_service_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::ServiceTabRequest {
      service_name: name.clone(),
      namespace: namespace.clone(),
      tab: ServiceDetailTab::Yaml,
    });
  });
  // Also trigger the YAML fetch
  super::kubernetes::get_service_yaml(name, namespace, cx);
}

// ==================== Deployment Tab Navigation ====================

/// Open deployment with YAML tab selected
pub fn open_statefulset_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(CurrentView::StatefulSets);
    state.set_selection(Selection::StatefulSet {
      name: name.clone(),
      namespace: namespace.clone(),
    });
    cx.emit(StateChanged::StatefulSetTabRequest {
      name: name.clone(),
      namespace: namespace.clone(),
      tab: crate::state::StatefulSetDetailTab::Yaml,
    });
  });
  super::kubernetes::get_statefulset_yaml(name, namespace, cx);
}

pub fn open_daemonset_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(CurrentView::DaemonSets);
    state.set_selection(Selection::DaemonSet {
      name: name.clone(),
      namespace: namespace.clone(),
    });
    cx.emit(StateChanged::DaemonSetTabRequest {
      name: name.clone(),
      namespace: namespace.clone(),
      tab: crate::state::DaemonSetDetailTab::Yaml,
    });
  });
  super::kubernetes::get_daemonset_yaml(name, namespace, cx);
}

pub fn open_job_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(CurrentView::Jobs);
    state.set_selection(Selection::Job {
      name: name.clone(),
      namespace: namespace.clone(),
    });
    cx.emit(StateChanged::JobTabRequest {
      name: name.clone(),
      namespace: namespace.clone(),
      tab: crate::state::JobDetailTab::Yaml,
    });
  });
  super::kubernetes::get_job_yaml(name, namespace, cx);
}

pub fn open_cronjob_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(CurrentView::CronJobs);
    state.set_selection(Selection::CronJob {
      name: name.clone(),
      namespace: namespace.clone(),
    });
    cx.emit(StateChanged::CronJobTabRequest {
      name: name.clone(),
      namespace: namespace.clone(),
      tab: crate::state::CronJobDetailTab::Yaml,
    });
  });
  super::kubernetes::get_cronjob_yaml(name, namespace, cx);
}

pub fn open_ingress_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(CurrentView::Ingresses);
    state.set_selection(Selection::Ingress {
      name: name.clone(),
      namespace: namespace.clone(),
    });
    cx.emit(StateChanged::IngressTabRequest {
      name: name.clone(),
      namespace: namespace.clone(),
      tab: crate::state::IngressDetailTab::Yaml,
    });
  });
  super::kubernetes::get_ingress_yaml(name, namespace, cx);
}

pub fn open_pvc_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(CurrentView::Pvcs);
    state.set_selection(Selection::Pvc {
      name: name.clone(),
      namespace: namespace.clone(),
    });
    cx.emit(StateChanged::PvcTabRequest {
      name: name.clone(),
      namespace: namespace.clone(),
      tab: crate::state::PvcDetailTab::Yaml,
    });
  });
  super::kubernetes::get_pvc_yaml(name, namespace, cx);
}

pub fn open_secret_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(CurrentView::Secrets);
    state.set_selection(Selection::Secret {
      name: name.clone(),
      namespace: namespace.clone(),
    });
    cx.emit(StateChanged::SecretTabRequest {
      name: name.clone(),
      namespace: namespace.clone(),
      tab: crate::state::SecretDetailTab::Yaml,
    });
  });
  super::kubernetes::get_secret_yaml(name, namespace, cx);
}

pub fn open_configmap_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(CurrentView::ConfigMaps);
    state.set_selection(Selection::ConfigMap {
      name: name.clone(),
      namespace: namespace.clone(),
    });
    cx.emit(StateChanged::ConfigMapTabRequest {
      name: name.clone(),
      namespace: namespace.clone(),
      tab: crate::state::ConfigMapDetailTab::Yaml,
    });
  });
  super::kubernetes::get_configmap_yaml(name, namespace, cx);
}

pub fn open_node_yaml(name: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(CurrentView::Cluster);
    state.set_selection(Selection::Node(name.clone()));
    cx.emit(StateChanged::ViewChanged);
    cx.emit(StateChanged::SelectionChanged);
    cx.emit(StateChanged::NodeTabRequest {
      name: name.clone(),
      tab: crate::state::NodeDetailTab::Yaml,
    });
  });
  super::kubernetes::get_node_yaml(name, cx);
}

pub fn open_deployment_yaml(name: String, namespace: String, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::DeploymentTabRequest {
      deployment_name: name.clone(),
      namespace: namespace.clone(),
      tab: DeploymentDetailTab::Yaml,
    });
  });
  // Also trigger the YAML fetch
  super::kubernetes::get_deployment_yaml(name, namespace, cx);
}

/// Request to open scale dialog for a deployment
pub fn request_scale_dialog(name: String, namespace: String, current_replicas: i32, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |_state, cx| {
    cx.emit(StateChanged::DeploymentScaleRequest {
      deployment_name: name,
      namespace,
      current_replicas,
    });
  });
}
