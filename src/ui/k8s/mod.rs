//! Kubernetes screens. Each kind is a short definition in [`kinds`]; layout
//! and behaviour come from [`crate::ui::resource`].

mod cluster_form;
mod clusters;
pub mod create_deployment;
pub mod create_service;
mod data;
mod events;
mod group;
mod join_dialog;
mod kinds;
mod namespaces;
mod node_tags;
mod nodes;
mod pods;
mod related;
mod scale_dialog;

use std::rc::Rc;

use dockside_core::kubernetes::K8sKind;
use gpui_kit::{AnyElement, App, ClickEvent, IntoElement, SharedString, Window};

pub use group::{ClusterGroup, GroupTab};

use self::related::EventsPane;
use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, LoadState, ObjectRef, StateChanged, StoredObject, docker_state};
use crate::ui::components::{Tone, render_k8s_error};
use crate::ui::destructive::{Destructive, shared_consequence};
use crate::ui::resource::{
  Action, BulkAction, Cell, ColumnSpec, Create, Fact, Noun, Pane, Resource, Section, YamlPane, YamlSource,
  delete_ticked,
};

/// What sets one kind of object apart. Everything common to all kinds, such
/// as namespace, age, labels, YAML, events, pinning and deletion, is added by
/// the blanket [`Resource`] implementation.
pub trait ObjectScreen: StoredObject {
  const NOUN: Noun;
  const ICON: AppIcon;
  const COLUMNS: &'static [ColumnSpec];
  const TABS: &'static [DetailTab];
  const CREATE: Option<Create> = None;

  fn status(&self) -> Option<(SharedString, Tone)> {
    None
  }
  /// The value of one of this kind's own columns.
  fn cell(&self, column: &'static str, cx: &App) -> Cell;
  fn facts(&self) -> Vec<Fact> {
    Vec::new()
  }
  fn sections(&self, _cx: &App) -> Vec<Section> {
    Vec::new()
  }
  fn actions(&self) -> Vec<Action> {
    Vec::new()
  }
  fn poll(_cx: &mut App) {}
  fn pane(&self, _tab: DetailTab, _window: &mut Window, _cx: &mut App) -> Option<Pane> {
    None
  }
}

const NAMESPACE: &str = "namespace";
const NAME: &str = "name";
const STATUS: &str = "status";
const AGE: &str = "age";

const fn name_column() -> ColumnSpec {
  ColumnSpec::new(NAME, "Name", 260.)
}
const fn status_column() -> ColumnSpec {
  ColumnSpec::new(STATUS, "Status", 165.)
}
const fn namespace_column() -> ColumnSpec {
  ColumnSpec::new(NAMESPACE, "Namespace", 150.).secondary()
}
const fn age_column() -> ColumnSpec {
  ColumnSpec::new(AGE, "Age", 80.).secondary()
}

fn object_id(object: &ObjectRef) -> SharedString {
  format!("{}/{}", object.namespace, object.name).into()
}

/// Objects the cluster itself depends on. Dockside doesn't offer to delete
/// them.
fn is_system(object: &ObjectRef) -> bool {
  if object.namespace == "default" && object.name == "kubernetes" {
    return true;
  }
  let workload = matches!(
    object.kind,
    K8sKind::Deployment | K8sKind::StatefulSet | K8sKind::DaemonSet | K8sKind::Pod | K8sKind::Service
  );
  workload
    && matches!(
      object.namespace.as_str(),
      "kube-system" | "kube-public" | "kube-node-lease"
    )
}

impl<T: ObjectScreen> Resource for T {
  const NOUN: Noun = <T as ObjectScreen>::NOUN;
  const ICON: AppIcon = <T as ObjectScreen>::ICON;
  const COLUMNS: &'static [ColumnSpec] = <T as ObjectScreen>::COLUMNS;
  const TABS: &'static [DetailTab] = <T as ObjectScreen>::TABS;
  const CREATE: Option<Create> = <T as ObjectScreen>::CREATE;

  fn id(&self) -> SharedString {
    object_id(&ObjectRef::of(self))
  }

  fn title(&self) -> SharedString {
    self.name().to_string().into()
  }

  fn cell(&self, column: &'static str, cx: &App) -> Cell {
    match column {
      NAME => Cell::Name(self.name().to_string().into()),
      NAMESPACE => Cell::text(self.namespace().to_string()),
      AGE => Cell::Ranked(self.age().to_string().into(), self.age().seconds()),
      STATUS => {
        let (label, tone) = ObjectScreen::status(self).unwrap_or_default();
        Cell::Status(label, tone)
      }
      other => ObjectScreen::cell(self, other, cx),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    ObjectScreen::status(self)
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    let mut facts = vec![Fact::new("Namespace", self.namespace().to_string())];
    facts.extend(self.facts());
    facts.push(Fact::new("Age", self.age().to_string()));
    let mut sections = vec![Section::Facts(facts)];
    sections.extend(ObjectScreen::sections(self, cx));
    sections.push(Section::labels(self.labels()));
    sections
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    let object = ObjectRef::of(self);
    let mut actions = ObjectScreen::actions(self);
    actions.push(Action::new("View YAML", gpui_kit::component::IconName::File, {
      let object = object.clone();
      move |_, cx| services::open_object(&object, DetailTab::Yaml, cx)
    }));
    actions.push(Action::new("Copy name", AppIcon::Copy, {
      let name = object.name.clone();
      move |_, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(name.clone()))
    }));
    let favorite = object.favorite();
    let pin = if services::is_favorite(&favorite, cx) {
      "Unpin from dashboard"
    } else {
      "Pin to dashboard"
    };
    actions.push(Action::new(pin, gpui_kit::component::IconName::Star, move |_, cx| {
      services::toggle_favorite(favorite.clone(), cx);
    }));
    if !is_system(&object) {
      actions.push(
        Action::new("Delete…", AppIcon::Trash, move |window, cx| {
          Destructive::DeleteK8s {
            kind: object.kind,
            name: object.name.clone(),
            namespace: object.namespace.clone(),
          }
          .request(window, cx);
        })
        .destructive(),
      );
    }
    actions
  }

  fn bulk_actions() -> Vec<BulkAction> {
    vec![
      BulkAction::new("Delete…", AppIcon::Trash, |ids, window, cx| {
        let delete = |item: &Self| {
          let object = ObjectRef::of(item);
          (!is_system(&object)).then_some(Destructive::DeleteK8s {
            kind: object.kind,
            name: object.name,
            namespace: object.namespace,
          })
        };
        delete_ticked(&ids, shared_consequence(T::KIND), delete, window, cx);
      })
      .destructive(),
    ]
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    match tab {
      DetailTab::Yaml => {
        let (object, saved) = (ObjectRef::of(self), ObjectRef::of(self));
        let source = YamlSource {
          load: Rc::new(move |cx| services::object_yaml::<T>(&object, cx)),
          save: Rc::new(move |yaml, on_finish, cx| {
            services::apply_object_yaml::<T>(&saved, yaml, cx, on_finish);
          }),
          unchanged: "Matches the cluster",
          apply: "Apply",
        };
        Some(YamlPane::open(source, window, cx))
      }
      DetailTab::Events => Some(EventsPane::open(
        T::KIND.api_name(),
        self.name().to_string(),
        Some(self.namespace().to_string()),
        cx,
      )),
      other => ObjectScreen::pane(self, other, window, cx),
    }
  }

  fn all(cx: &App) -> Vec<Self> {
    T::stored(docker_state(cx).read(cx)).0.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    T::stored(docker_state(cx).read(cx)).1.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_objects::<T>(cx);
  }

  fn render_failure(error: &str, cx: &App) -> AnyElement {
    let retry = |_: &ClickEvent, _: &mut Window, cx: &mut App| <T as Resource>::refresh(cx);
    render_k8s_error(<T as Resource>::NOUN.many, error, retry, cx).into_any_element()
  }

  fn poll(cx: &mut App) {
    <T as ObjectScreen>::poll(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    ObjectRef::from_selection(&docker_state(cx).read(cx).selection)
      .filter(|object| object.kind == T::KIND)
      .map(|object| object_id(&object))
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map(|item| ObjectRef::of(item).selection()).unwrap_or_default();
    docker_state(cx).update(cx, |state, cx| {
      state.set_selection(selection);
      cx.emit(StateChanged::SelectionChanged);
    });
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    match event {
      StateChanged::ObjectsUpdated(kind) => *kind == T::KIND,
      StateChanged::PodMetricsUpdated => T::KIND == K8sKind::Pod,
      StateChanged::SelectionChanged | StateChanged::ViewChanged | StateChanged::KubeContextSwitched => true,
      _ => false,
    }
  }

  fn take_requested_tab(&self, cx: &mut App) -> Option<DetailTab> {
    services::take_requested_tab(&ObjectRef::of(self).key(), cx)
  }
}
