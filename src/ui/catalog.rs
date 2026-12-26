//! Every kind of resource, for what works on any of them: finding one,
//! creating one, and acting on the selected one.

use dockside_core::colima::Machine;
use dockside_core::docker::{BuildRecord, ComposeProject, ContainerInfo, ImageInfo, NetworkInfo, VolumeInfo};
use dockside_core::kubernetes::{
  ConfigMapInfo, CronJobInfo, DaemonSetInfo, DeploymentInfo, HelmRelease, IngressInfo, JobInfo, KubeContextInfo,
  NamespaceInfo, NodeInfo, PodInfo, PvcInfo, SecretInfo, ServiceInfo, StatefulSetInfo,
};
use dockside_core::models::ModelInfo;
use gpui_kit::{App, SharedString, Window};

use super::resource::{Action, Create, Noun, Resource};
use crate::assets::AppIcon;
use crate::services;
use crate::state::{CurrentView, DetailTab, Forward, LoadState, StateChanged, docker_state, settings_state};

/// One resource, as the finder lists it.
pub struct Row {
  pub id: SharedString,
  pub title: SharedString,
  pub status: Option<SharedString>,
}

/// The resource whose details are open.
pub struct Selected {
  pub id: SharedString,
  pub title: SharedString,
  pub noun: Noun,
  pub actions: Vec<Action>,
  pub tabs: &'static [DetailTab],
}

pub struct Kind {
  pub view: CurrentView,
  pub noun: Noun,
  pub icon: AppIcon,
  pub create: Option<Create>,
  pub commands: fn() -> Vec<Action>,
  pub rows: fn(&App) -> Vec<Row>,
  selected: fn(&App) -> Option<Selected>,
  select: fn(&str, &mut App),
  load: fn(&mut App),
}

fn rows<R: Resource>(cx: &App) -> Vec<Row> {
  let rows = R::all(cx).into_iter();
  rows
    .map(|row| Row {
      id: row.id(),
      title: row.title(),
      status: row.status().map(|(label, _)| label),
    })
    .collect()
}

fn selected<R: Resource>(cx: &App) -> Option<Selected> {
  let id = R::selected_id(cx)?;
  let row = R::all(cx).into_iter().find(|row| row.id() == id)?;
  Some(Selected {
    title: row.title(),
    noun: R::NOUN,
    actions: row.actions(cx),
    tabs: row.tabs(),
    id,
  })
}

fn select<R: Resource>(id: &str, cx: &mut App) {
  let row = R::all(cx).into_iter().find(|row| *row.id() == *id);
  R::select(row.as_ref(), cx);
}

fn load<R: Resource>(cx: &mut App) {
  if matches!(R::load_state(cx), LoadState::NotLoaded) {
    R::refresh(cx);
  }
}

fn kind<R: Resource>(view: CurrentView) -> Kind {
  Kind {
    view,
    noun: R::NOUN,
    icon: R::ICON,
    create: R::CREATE,
    commands: R::collection_actions,
    rows: rows::<R>,
    selected: selected::<R>,
    select: select::<R>,
    load: load::<R>,
  }
}

/// The kinds of what is turned on.
pub fn kinds(cx: &App) -> Vec<Kind> {
  use CurrentView as View;
  let has_kubernetes = settings_state(cx).read(cx).settings.kubernetes_enabled;
  let mut kinds = vec![
    kind::<ContainerInfo>(View::Containers),
    kind::<ComposeProject>(View::Compose),
    kind::<ImageInfo>(View::Images),
    kind::<BuildRecord>(View::Builds),
    kind::<VolumeInfo>(View::Volumes),
    kind::<NetworkInfo>(View::Networks),
    kind::<Machine>(View::Machines),
    kind::<ModelInfo>(View::Models),
  ];
  if has_kubernetes {
    kinds.extend([
      kind::<PodInfo>(View::Pods),
      kind::<DeploymentInfo>(View::Deployments),
      kind::<StatefulSetInfo>(View::StatefulSets),
      kind::<DaemonSetInfo>(View::DaemonSets),
      kind::<JobInfo>(View::Jobs),
      kind::<CronJobInfo>(View::CronJobs),
      kind::<ServiceInfo>(View::Services),
      kind::<IngressInfo>(View::Ingresses),
      kind::<Forward>(View::Forwards),
      kind::<HelmRelease>(View::Releases),
      kind::<ConfigMapInfo>(View::ConfigMaps),
      kind::<SecretInfo>(View::Secrets),
      kind::<PvcInfo>(View::Pvcs),
      kind::<NodeInfo>(View::Nodes),
      kind::<NamespaceInfo>(View::Namespaces),
      kind::<KubeContextInfo>(View::Clusters),
    ]);
  }
  kinds
}

impl Kind {
  /// Go to one of these.
  pub fn open(&self, id: &str, cx: &mut App) {
    services::set_view(self.view, cx);
    (self.select)(id, cx);
  }
}

pub fn selection(cx: &App) -> Option<Selected> {
  kinds(cx).iter().find_map(|kind| (kind.selected)(cx))
}

/// Load the lists nobody has opened yet.
pub fn load_all(cx: &mut App) {
  for kind in kinds(cx) {
    (kind.load)(cx);
  }
}

/// Create one of what the current page shows.
pub fn create(window: &mut Window, cx: &mut App) {
  let view = docker_state(cx).read(cx).current_view;
  let create = kinds(cx).into_iter().find(|kind| kind.view == view);
  match create.and_then(|kind| kind.create) {
    Some(create) => (create.open)(window, cx),
    None => services::report_failure("There is nothing to create on this page".into(), cx),
  }
}

/// Run the first of `labels` the selected resource offers. `verb` says what
/// that would do.
pub fn run_on_selection(verb: &str, labels: &[&str], window: &mut Window, cx: &mut App) {
  let Some(selected) = selection(cx) else {
    services::report_failure(format!("Select what to {verb} first"), cx);
    return;
  };
  let action = selected
    .actions
    .iter()
    .find(|action| labels.contains(&action.label.as_ref()));
  match action {
    Some(action) => action.run(window, cx),
    None => services::report_failure(format!("Can't {verb} {}", selected.title), cx),
  }
}

/// Open the first of `tabs` the selected resource has. `what` is in them.
pub fn show_tab_of_selection(what: &str, tabs: &[DetailTab], cx: &mut App) {
  let Some(selected) = selection(cx) else {
    services::report_failure("Select something first".into(), cx);
    return;
  };
  let Some(tab) = tabs.iter().find(|tab| selected.tabs.contains(tab)) else {
    services::report_failure(
      format!("The {} {} has no {what}", selected.noun.one, selected.title),
      cx,
    );
    return;
  };
  docker_state(cx).update(cx, |state, cx| {
    state.requested_tab = Some((selected.id.to_string(), *tab));
    cx.emit(StateChanged::SelectionChanged);
  });
}
