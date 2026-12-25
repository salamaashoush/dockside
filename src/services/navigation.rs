//! View and tab navigation functions

use gpui_kit::App;

use crate::state::{
  ContainerDetailTab, CurrentView, DeploymentDetailTab, DetailTab, MachineDetailTab, ObjectRef, PodDetailTab,
  Selection, ServiceDetailTab, StateChanged, docker_state, settings_state,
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

/// Show one Kubernetes object, whatever view is open now.
pub fn open_object(object: ObjectRef, tab: DetailTab, cx: &mut App) {
  docker_state(cx).update(cx, |state, cx| {
    state.set_view(object.view());
    state.set_selection(object.selection());
    state.requested_tab = Some((object, tab));
    cx.emit(StateChanged::ViewChanged);
    cx.emit(StateChanged::SelectionChanged);
  });
}
