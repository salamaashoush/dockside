//! Every action that destroys something, and the one way to ask about it.
//!
//! Views never call the delete services directly. They describe what the user
//! asked for as a [`Destructive`] and hand it to [`Destructive::request`],
//! which confirms first unless the user turned confirmation off.

use gpui_kit::component::{WindowExt, button::ButtonVariant};
use gpui_kit::{App, Window};

use crate::services::{self, Removal};
use crate::state::{Selection, settings_state};
use dockside_core::colima::MachineId;
use dockside_core::kubernetes::K8sKind;
pub use dockside_core::models::RunnerKind;

fn consequence(kind: K8sKind) -> &'static str {
  match kind {
    K8sKind::Pod => "Its controller, if it has one, will start a replacement.",
    K8sKind::Deployment | K8sKind::StatefulSet | K8sKind::DaemonSet => "Its pods will be terminated.",
    K8sKind::Job => "Its pods and their logs will be removed.",
    K8sKind::CronJob => "No further runs will be scheduled.",
    K8sKind::Service => "Clients using it will lose their connection.",
    K8sKind::Ingress => "Its hosts will stop routing to the cluster.",
    K8sKind::Pvc => "The data on its volume may be deleted with it.",
    K8sKind::Secret | K8sKind::ConfigMap => "Pods that reference it may fail to start.",
  }
}

/// [`consequence`] of deleting several.
pub fn shared_consequence(kind: K8sKind) -> &'static str {
  match kind {
    K8sKind::Pod => "Controllers start replacements for the pods they manage.",
    K8sKind::Deployment | K8sKind::StatefulSet | K8sKind::DaemonSet => "Their pods will be terminated.",
    K8sKind::Job => "Their pods and logs will be removed.",
    K8sKind::CronJob => "No further runs will be scheduled.",
    K8sKind::Service => "Clients using them will lose their connection.",
    K8sKind::Ingress => "Their hosts will stop routing to the cluster.",
    K8sKind::Pvc => "The data on their volumes may be deleted with them.",
    K8sKind::Secret | K8sKind::ConfigMap => "Pods that reference them may fail to start.",
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destructive {
  DeleteContainer {
    id: String,
    name: String,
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
  },
  DeleteMachine {
    name: String,
  },
  DeleteMachineData {
    name: String,
  },
  DeleteModel {
    runner: RunnerKind,
    name: String,
  },
  /// Only if it is still stopped by then.
  DeleteStoppedContainer {
    id: String,
    name: String,
  },
  ClearBuildCache,
  /// Every ticked row of a list.
  Several {
    /// What they are called, such as `volumes`.
    many: &'static str,
    consequence: String,
    items: Vec<Destructive>,
  },
  RemoveModelRunner {
    with_models: bool,
  },
  RestartForKubernetes {
    machine: String,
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
  ResetKubernetes {
    machine: String,
  },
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
      Selection::Project(name) => Some(Self::ComposeDown { project: name.clone() }),
      Selection::Cluster(name) => Some(Self::RemoveKubeContext { name: name.clone() }),
      Selection::Namespace(name) => Some(Self::DeleteNamespace { name: name.clone() }),
      Selection::Model { runner, name } => Some(Self::DeleteModel {
        runner: *runner,
        name: name.clone(),
      }),
      Selection::Machine(MachineId::Host) | Selection::Node(_) | Selection::Event(_) | Selection::None => None,
    }
  }

  pub fn prompt(&self) -> Prompt {
    let (title, consequence, action) = match self {
      Self::DeleteContainer { name, .. } | Self::DeleteStoppedContainer { name, .. } => (
        format!("Delete container “{name}”?"),
        "Files written inside it are lost. Named volumes are kept.".into(),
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
      Self::ComposeDown { project } => (
        format!("Take down “{project}”?"),
        "Its containers and networks are removed. Named volumes are kept.".into(),
        "Take down",
      ),
      Self::DeleteMachine { name } => (
        format!("Delete machine “{name}”?"),
        "Its containers, images and volumes stay on disk. Create a machine with the same name to get them back.".into(),
        "Delete",
      ),
      Self::DeleteMachineData { name } => (
        format!("Delete machine “{name}” and its data?"),
        "Every container, image and volume inside it is permanently lost.".into(),
        "Delete everything",
      ),
      Self::DeleteModel { name, .. } => (
        format!("Delete model “{name}”?"),
        "Using it again means downloading it again.".into(),
        "Delete",
      ),
      Self::ClearBuildCache => (
        "Clear the build cache?".into(),
        "The next builds take longer.".into(),
        "Clear",
      ),
      Self::Several { items, .. } if items.len() == 1 => return items[0].prompt(),
      Self::Several {
        many,
        consequence,
        items,
      } => (
        format!("Delete {} {many}?", items.len()),
        consequence.clone(),
        "Delete",
      ),
      Self::RemoveModelRunner { with_models: false } => (
        "Remove the model runner?".into(),
        "Its models stay on disk, and are back when you set it up again.".into(),
        "Remove",
      ),
      Self::RemoveModelRunner { with_models: true } => (
        "Remove the model runner and its models?".into(),
        "Using a model again means downloading it again.".into(),
        "Remove everything",
      ),
      Self::RestartForKubernetes { machine } => (
        format!("Enable Kubernetes on “{machine}”?"),
        "The machine restarts, which stops its containers for a few minutes.".into(),
        "Enable",
      ),
      Self::DeleteK8s { kind, name, namespace } => (
        format!("Delete {} “{name}”?", kind.noun()),
        format!("In namespace {namespace}. {}", consequence(*kind)),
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
        "Its pods move to other nodes, and nothing new is scheduled there until you uncordon it. Pods that nothing would recreate stay.".into(),
        "Drain",
      ),
      Self::RemoveKubeContext { name } => (
        format!("Remove context “{name}”?"),
        "It is removed from your kubeconfig. The cluster itself is not affected.".into(),
        "Remove",
      ),
      Self::ResetKubernetes { machine } => (
        format!("Reset Kubernetes on “{machine}”?"),
        "Every workload and all data in its cluster is permanently lost.".into(),
        "Reset",
      ),
    };
    Prompt {
      title,
      consequence,
      action,
    }
  }

  /// Everything in `items` at once. `None` when there is nothing to delete.
  pub fn several(many: &'static str, consequence: impl Into<String>, items: Vec<Self>) -> Option<Self> {
    (!items.is_empty()).then_some(Self::Several {
      many,
      consequence: consequence.into(),
      items,
    })
  }

  /// Confirm with the user, then carry it out.
  pub fn request(self, window: &mut Window, cx: &mut App) {
    let prompt = self.prompt();
    confirm(prompt, window, cx, move |_, cx| self.clone().run(cx));
  }

  /// What this deletes and what that is called, if that is all it does.
  fn into_removal(self) -> Result<(String, Removal), Self> {
    Ok(match self {
      Self::DeleteContainer { id, name } => (name, Removal::Container { id, force: true }),
      Self::DeleteStoppedContainer { id, name } => (name, Removal::Container { id, force: false }),
      Self::DeleteImage { id, name } => (name, Removal::Image(id)),
      Self::DeleteVolume { name } => (name.clone(), Removal::Volume(name)),
      Self::DeleteNetwork { id, name } => (name, Removal::Network(id)),
      Self::DeleteModel { runner, name } => (name.clone(), Removal::Model(runner, name)),
      Self::ClearBuildCache => ("build cache".into(), Removal::BuildCache),
      Self::DeleteK8s { kind, name, namespace } => (name.clone(), Removal::Object { kind, name, namespace }),
      other => return Err(other),
    })
  }

  fn run(self, cx: &mut App) {
    let other = match self.into_removal() {
      Ok(removal) => return services::remove_all("items", vec![removal], cx),
      Err(other) => other,
    };
    match other {
      Self::Several { many, items, .. } => {
        let removals = items.into_iter().filter_map(|item| item.into_removal().ok());
        services::remove_all(many, removals.collect(), cx);
      }
      Self::KillContainer { id, .. } => services::kill_container(id, cx),
      Self::ComposeDown { project } => services::compose_down(project, cx),
      Self::DeleteMachine { name } => services::delete_machine(&name, false, cx),
      Self::DeleteMachineData { name } => services::delete_machine(&name, true, cx),
      Self::RemoveModelRunner { with_models } => services::remove_model_runner(with_models, cx),
      Self::RestartForKubernetes { machine } => services::enable_kubernetes(&machine, cx),
      Self::ForceDeletePod { name, namespace } => services::force_delete_pod(name, namespace, cx),
      Self::DeleteNamespace { name } => services::delete_namespace(name, cx),
      Self::DrainNode { name } => services::drain_node(&name, cx),
      Self::RemoveKubeContext { name } => services::remove_kube_context(name, cx),
      Self::ResetKubernetes { machine } => services::reset_kubernetes(&machine, cx),
      Self::DeleteContainer { .. }
      | Self::DeleteStoppedContainer { .. }
      | Self::DeleteImage { .. }
      | Self::DeleteVolume { .. }
      | Self::DeleteNetwork { .. }
      | Self::DeleteModel { .. }
      | Self::ClearBuildCache
      | Self::DeleteK8s { .. } => unreachable!("these are removals"),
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
  fn several_items_are_asked_about_once() {
    let volume = |name: &str| Destructive::DeleteVolume { name: name.into() };
    let several = |items| Destructive::several("volumes", "All data in them is permanently lost.", items);
    assert_eq!(several(Vec::new()), None);
    assert_eq!(several(vec![volume("a")]).unwrap().prompt(), volume("a").prompt());
    let prompt = several(vec![volume("a"), volume("b")]).unwrap().prompt();
    assert_eq!(prompt.title, "Delete 2 volumes?");
    assert_eq!(prompt.consequence, "All data in them is permanently lost.");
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
