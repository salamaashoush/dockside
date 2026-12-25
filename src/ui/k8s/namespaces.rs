use dockside_core::kubernetes::NamespaceInfo;
use gpui_kit::component::IconName;
use gpui_kit::{AnyElement, App, ClickEvent, IntoElement, SharedString, Window};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{CurrentView, DetailTab, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{Tone, render_k8s_error};
use crate::ui::destructive::Destructive;
use crate::ui::prompt::{Field, ask};
use crate::ui::resource::{Action, Cell, ColumnSpec, Create, Fact, Noun, Pane, Resource, Section};

/// Kubernetes needs these, and refuses to delete them or breaks without them.
fn is_built_in(name: &str) -> bool {
  matches!(name, "default" | "kube-system" | "kube-public" | "kube-node-lease")
}

fn create(window: &mut Window, cx: &mut App) {
  let fields = vec![Field::new("Name", "", window, cx).hint("Lowercase letters, digits and dashes.")];
  ask(
    "Create namespace",
    "Create",
    fields,
    |values, _, cx| services::create_namespace(values[0].clone(), cx),
    window,
    cx,
  );
}

/// How many pods run in the namespace, when all namespaces are listed.
fn pods(namespace: &str, cx: &App) -> Option<usize> {
  let state = docker_state(cx).read(cx);
  (state.selected_namespace == "all" && matches!(state.pods_state, LoadState::Loaded))
    .then(|| state.pods.iter().filter(|pod| pod.namespace == namespace).count())
}

impl Resource for NamespaceInfo {
  const NOUN: Noun = Noun {
    one: "namespace",
    many: "namespaces",
  };
  const ICON: AppIcon = AppIcon::Files;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 260.),
    ColumnSpec::new("status", "Status", 130.),
    ColumnSpec::new("pods", "Pods", 90.).secondary(),
    ColumnSpec::new("age", "Age", 80.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info];
  const CREATE: Option<Create> = Some(Create {
    label: "Create namespace…",
    open: create,
  });

  fn id(&self) -> SharedString {
    self.name.clone().into()
  }

  fn title(&self) -> SharedString {
    self.name.clone().into()
  }

  fn cell(&self, column: &'static str, cx: &App) -> Cell {
    match column {
      "name" => Cell::Name(self.name.clone().into()),
      "status" => {
        let (label, tone) = self.status().unwrap_or_default();
        Cell::Status(label, tone)
      }
      "pods" => match pods(&self.name, cx) {
        Some(count) => Cell::Ranked(count.to_string().into(), i64::try_from(count).unwrap_or(i64::MAX)),
        None => Cell::Ranked(SharedString::default(), -1),
      },
      _ => Cell::Ranked(self.age.to_string().into(), self.age.seconds()),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    let tone = if self.status == "Active" {
      Tone::Success
    } else {
      Tone::Warning
    };
    Some((self.status.clone().into(), tone))
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    vec![
      Section::Facts(vec![
        Fact::optional("Pods", pods(&self.name, cx).map(|count| count.to_string())),
        Fact::new("Age", self.age.to_string()),
      ]),
      Section::labels(&self.labels),
    ]
  }

  fn actions(&self, _cx: &App) -> Vec<Action> {
    let (shown, copied) = (self.name.clone(), self.name.clone());
    let mut actions = vec![
      Action::new("Show its workloads", IconName::Eye, move |_, cx| {
        services::set_namespace(shown.clone(), cx);
        services::set_view(CurrentView::Workloads, cx);
      })
      .prominent(),
      Action::new("Copy name", AppIcon::Copy, move |_, cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copied.clone()));
      }),
    ];
    if !is_built_in(&self.name) {
      let name = self.name.clone();
      actions.push(
        Action::new("Delete…", AppIcon::Trash, move |window, cx| {
          Destructive::DeleteNamespace { name: name.clone() }.request(window, cx);
        })
        .destructive(),
      );
    }
    actions
  }

  fn pane(&self, _tab: DetailTab, _window: &mut Window, _cx: &mut App) -> Option<Pane> {
    None
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).namespace_list.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).namespaces_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_namespaces(cx);
  }

  fn render_failure(error: &str, cx: &App) -> AnyElement {
    let retry = |_: &ClickEvent, _: &mut Window, cx: &mut App| Self::refresh(cx);
    render_k8s_error(Self::NOUN.many, error, retry, cx).into_any_element()
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Namespace(name) => Some(name.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |namespace| {
      Selection::Namespace(namespace.name.clone())
    });
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::NamespacesUpdated
        | StateChanged::ObjectsUpdated(dockside_core::kubernetes::K8sKind::Pod)
        | StateChanged::SelectionChanged
        | StateChanged::ViewChanged
        | StateChanged::KubeContextSwitched
    )
  }

  fn take_requested_tab(&self, _cx: &mut App) -> Option<DetailTab> {
    None
  }
}
