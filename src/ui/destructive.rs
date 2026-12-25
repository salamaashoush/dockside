//! Every action that destroys something, and the one way to ask about it.
//!
//! Views never call the delete services directly. They describe what the user
//! asked for as a [`Destructive`] and hand it to [`Destructive::request`],
//! which confirms first unless the user turned confirmation off.

use gpui_kit::component::{WindowExt, button::ButtonVariant};
use gpui_kit::{App, Window};

use crate::colima::MachineId;
use crate::services;
use crate::state::{Selection, settings_state};

/// Namespaced Kubernetes objects that share one delete flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
  fn noun(self) -> &'static str {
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

  fn consequence(self) -> &'static str {
    match self {
      Self::Pod => "Its controller, if it has one, will start a replacement.",
      Self::Deployment | Self::StatefulSet | Self::DaemonSet => "Its pods will be terminated.",
      Self::Job => "Its pods and their logs will be removed.",
      Self::CronJob => "No further runs will be scheduled.",
      Self::Service => "Clients using it will lose their connection.",
      Self::Ingress => "Its hosts will stop routing to the cluster.",
      Self::Pvc => "The data on its volume may be deleted with it.",
      Self::Secret | Self::ConfigMap => "Pods that reference it may fail to start.",
    }
  }

  fn delete(self, name: String, namespace: String, cx: &mut App) {
    match self {
      Self::Pod => services::delete_pod(name, namespace, cx),
      Self::Deployment => services::delete_deployment(name, namespace, cx),
      Self::StatefulSet => services::delete_statefulset(name, namespace, cx),
      Self::DaemonSet => services::delete_daemonset(name, namespace, cx),
      Self::Job => services::delete_job(name, namespace, cx),
      Self::CronJob => services::delete_cronjob(name, namespace, cx),
      Self::Service => services::delete_service(name, namespace, cx),
      Self::Ingress => services::delete_ingress(name, namespace, cx),
      Self::Pvc => services::delete_pvc(name, namespace, cx),
      Self::Secret => services::delete_secret(name, namespace, cx),
      Self::ConfigMap => services::delete_configmap(name, namespace, cx),
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destructive {
  DeleteContainer {
    id: String,
    name: String,
  },
  /// Every container ticked in the list.
  DeleteSelectedContainers {
    count: usize,
  },
  KillContainer {
    id: String,
    name: String,
  },
  DeleteImage {
    id: String,
    name: String,
  },
  DeleteVolume {
    name: String,
  },
  DeleteNetwork {
    id: String,
    name: String,
  },
  ComposeDown {
    project: String,
    working_dir: Option<String>,
    config_files: Vec<String>,
  },
  DeleteMachine {
    name: String,
  },
  DeleteK8s {
    kind: K8sKind,
    name: String,
    namespace: String,
  },
  ForceDeletePod {
    name: String,
    namespace: String,
  },
  DeleteNamespace {
    name: String,
  },
  DrainNode {
    name: String,
  },
  RemoveKubeContext {
    name: String,
  },
  ResetKubernetes,
}

/// What the confirmation dialog says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
  pub title: String,
  pub consequence: String,
  /// The verb on the confirming button.
  pub action: &'static str,
}

impl Destructive {
  /// The delete action for the current selection, if it has one.
  pub fn delete_selection(selection: &Selection) -> Option<Self> {
    let k8s = |kind, name: &str, namespace: &str| {
      Some(Self::DeleteK8s {
        kind,
        name: name.to_string(),
        namespace: namespace.to_string(),
      })
    };
    match selection {
      Selection::Container(container) => Some(Self::DeleteContainer {
        id: container.id.clone(),
        name: container.name.clone(),
      }),
      Selection::Image(image) => Some(Self::DeleteImage {
        id: image.id.clone(),
        name: image.display_name(),
      }),
      Selection::Volume(name) => Some(Self::DeleteVolume { name: name.clone() }),
      Selection::Network(id) => Some(Self::DeleteNetwork {
        id: id.clone(),
        name: id.chars().take(12).collect(),
      }),
      Selection::Machine(MachineId::Colima(name)) => Some(Self::DeleteMachine { name: name.clone() }),
      Selection::Pod { name, namespace } => k8s(K8sKind::Pod, name, namespace),
      Selection::Deployment { name, namespace } => k8s(K8sKind::Deployment, name, namespace),
      Selection::StatefulSet { name, namespace } => k8s(K8sKind::StatefulSet, name, namespace),
      Selection::DaemonSet { name, namespace } => k8s(K8sKind::DaemonSet, name, namespace),
      Selection::Job { name, namespace } => k8s(K8sKind::Job, name, namespace),
      Selection::CronJob { name, namespace } => k8s(K8sKind::CronJob, name, namespace),
      Selection::Service { name, namespace } => k8s(K8sKind::Service, name, namespace),
      Selection::Ingress { name, namespace } => k8s(K8sKind::Ingress, name, namespace),
      Selection::Pvc { name, namespace } => k8s(K8sKind::Pvc, name, namespace),
      Selection::Secret { name, namespace } => k8s(K8sKind::Secret, name, namespace),
      Selection::ConfigMap { name, namespace } => k8s(K8sKind::ConfigMap, name, namespace),
      Selection::Machine(MachineId::Host) | Selection::Node(_) | Selection::None => None,
    }
  }

  pub fn prompt(&self) -> Prompt {
    let (title, consequence, action) = match self {
      Self::DeleteContainer { name, .. } => (
        format!("Delete container “{name}”?"),
        "Files written inside it are lost. Named volumes are kept.".into(),
        "Delete",
      ),
      Self::DeleteSelectedContainers { count: 1 } => (
        "Delete 1 selected container?".into(),
        "Files written inside it are lost. Named volumes are kept.".into(),
        "Delete",
      ),
      Self::DeleteSelectedContainers { count } => (
        format!("Delete {count} selected containers?"),
        "Files written inside them are lost. Named volumes are kept.".into(),
        "Delete",
      ),
      Self::KillContainer { name, .. } => (
        format!("Kill container “{name}”?"),
        "It stops immediately, without a chance to save its state.".into(),
        "Kill",
      ),
      Self::DeleteImage { name, .. } => (
        format!("Delete image “{name}”?"),
        "Using it again means pulling or rebuilding it.".into(),
        "Delete",
      ),
      Self::DeleteVolume { name } => (
        format!("Delete volume “{name}”?"),
        "All data in it is permanently lost.".into(),
        "Delete",
      ),
      Self::DeleteNetwork { name, .. } => (
        format!("Delete network “{name}”?"),
        "Containers will no longer be able to reach each other through it.".into(),
        "Delete",
      ),
      Self::ComposeDown { project, .. } => (
        format!("Take down “{project}”?"),
        "Its containers and networks are removed. Named volumes are kept.".into(),
        "Take down",
      ),
      Self::DeleteMachine { name } => (
        format!("Delete machine “{name}”?"),
        "Every container, image and volume inside it is permanently lost.".into(),
        "Delete",
      ),
      Self::DeleteK8s { kind, name, namespace } => (
        format!("Delete {} “{name}”?", kind.noun()),
        format!("In namespace {namespace}. {}", kind.consequence()),
        "Delete",
      ),
      Self::ForceDeletePod { name, namespace } => (
        format!("Force delete pod “{name}”?"),
        format!("In namespace {namespace}. Its processes may keep running on the node after the pod is gone."),
        "Force delete",
      ),
      Self::DeleteNamespace { name } => (
        format!("Delete namespace “{name}”?"),
        "Everything in it is deleted too: workloads, services, secrets and volume claims.".into(),
        "Delete",
      ),
      Self::DrainNode { name } => (
        format!("Drain node “{name}”?"),
        "Its pods are evicted and nothing new is scheduled there until you uncordon it.".into(),
        "Drain",
      ),
      Self::RemoveKubeContext { name } => (
        format!("Remove context “{name}”?"),
        "It is removed from your kubeconfig. The cluster itself is not affected.".into(),
        "Remove",
      ),
      Self::ResetKubernetes => (
        "Reset Kubernetes?".into(),
        "Every workload and all data in the local cluster is permanently lost.".into(),
        "Reset",
      ),
    };
    Prompt {
      title,
      consequence,
      action,
    }
  }

  /// Confirm with the user, then carry it out.
  pub fn request(self, window: &mut Window, cx: &mut App) {
    let prompt = self.prompt();
    confirm(prompt, window, cx, move |_, cx| self.clone().run(cx));
  }

  fn run(self, cx: &mut App) {
    match self {
      Self::DeleteContainer { id, .. } => services::delete_container(id, cx),
      Self::DeleteSelectedContainers { .. } => services::bulk_action_containers("delete", cx),
      Self::KillContainer { id, .. } => services::kill_container(id, cx),
      Self::DeleteImage { id, .. } => services::delete_image(id, cx),
      Self::DeleteVolume { name } => services::delete_volume(name, cx),
      Self::DeleteNetwork { id, .. } => services::delete_network(id, cx),
      Self::ComposeDown {
        project,
        working_dir,
        config_files,
      } => services::compose_down(project, working_dir, config_files, cx),
      Self::DeleteMachine { name } => services::delete_machine(name, cx),
      Self::DeleteK8s { kind, name, namespace } => kind.delete(name, namespace, cx),
      Self::ForceDeletePod { name, namespace } => services::force_delete_pod(name, namespace, cx),
      Self::DeleteNamespace { name } => services::delete_namespace(name, cx),
      Self::DrainNode { name } => services::drain_node(name, cx),
      Self::RemoveKubeContext { name } => services::remove_kube_context(name, cx),
      Self::ResetKubernetes => services::reset_colima_kubernetes(cx),
    }
  }
}

/// Ask before running `run`, or run it at once when the user has turned
/// confirmation off in Settings.
pub fn confirm(prompt: Prompt, window: &mut Window, cx: &mut App, run: impl Fn(&mut Window, &mut App) + 'static) {
  if !settings_state(cx).read(cx).settings.confirm_destructive {
    run(window, cx);
    return;
  }
  let run = std::rc::Rc::new(run);
  window.open_alert_dialog(cx, move |dialog, _, _| {
    let run = std::rc::Rc::clone(&run);
    dialog
      .confirm()
      .title(prompt.title.clone())
      .description(prompt.consequence.clone())
      .ok_text(prompt.action)
      .ok_variant(ButtonVariant::Danger)
      .on_ok(move |_, window, cx| {
        run(window, cx);
        true
      })
  });
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn prompts_name_the_object_and_the_consequence() {
    let prompt = Destructive::DeleteVolume { name: "pgdata".into() }.prompt();
    assert_eq!(prompt.title, "Delete volume “pgdata”?");
    assert_eq!(prompt.action, "Delete");
    assert!(prompt.consequence.contains("permanently lost"));

    let prompt = Destructive::DeleteK8s {
      kind: K8sKind::Pvc,
      name: "data-0".into(),
      namespace: "shop".into(),
    }
    .prompt();
    assert_eq!(prompt.title, "Delete volume claim “data-0”?");
    assert!(prompt.consequence.starts_with("In namespace shop."));
  }

  #[test]
  fn selections_without_a_delete_action() {
    assert_eq!(Destructive::delete_selection(&Selection::None), None);
    assert_eq!(
      Destructive::delete_selection(&Selection::Machine(MachineId::Host)),
      None
    );
    assert_eq!(Destructive::delete_selection(&Selection::Node("n1".into())), None);
    assert_eq!(
      Destructive::delete_selection(&Selection::Volume("v".into())),
      Some(Destructive::DeleteVolume { name: "v".into() })
    );
  }
}
