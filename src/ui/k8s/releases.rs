//! What Helm installed.

use dockside_core::kubernetes::{HelmObject, HelmRelease, K8sKind};
use dockside_core::time::format_local;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::{AnyElement, App, ClickEvent, ClipboardItem, IntoElement, SharedString, Window};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, LoadState, ObjectRef, Selection, StateChanged, docker_state};
use crate::ui::components::{Tone, render_k8s_error};
use crate::ui::destructive::Destructive;
use crate::ui::form::{Field, FormDialog, Page, Reader};
use crate::ui::resource::{Action, Cell, ColumnSpec, Fact, Item, Noun, Pane, Resource, Section, TextPane, message};

fn status(status: &str) -> (SharedString, Tone) {
  match status {
    "deployed" => ("Deployed".into(), Tone::Success),
    "failed" => ("Failed".into(), Tone::Danger),
    "superseded" => ("Replaced".into(), Tone::Neutral),
    "uninstalled" => ("Uninstalled".into(), Tone::Neutral),
    "uninstalling" => ("Uninstalling".into(), Tone::Info),
    // Helm refuses to touch one that was interrupted here.
    "pending-install" => ("Installing".into(), Tone::Info),
    "pending-upgrade" => ("Upgrading".into(), Tone::Info),
    "pending-rollback" => ("Rolling back".into(), Tone::Info),
    other => (other.to_string().into(), Tone::Neutral),
  }
}

/// Leads to what Dockside has a page for.
fn object_item(object: &HelmObject) -> Item {
  let kind = K8sKind::ALL.into_iter().find(|kind| kind.api_name() == object.kind);
  let icon = match kind {
    Some(K8sKind::Service | K8sKind::Ingress) => AppIcon::Service,
    Some(K8sKind::Secret | K8sKind::ConfigMap) | None => AppIcon::Config,
    Some(K8sKind::Pvc) => AppIcon::Volume,
    Some(K8sKind::Pod) => AppIcon::Pod,
    Some(_) => AppIcon::Deployment,
  };
  let item = Item::new(icon, object.name.clone()).badge(object.kind.clone(), Tone::Neutral);
  let Some(kind) = kind else { return item };
  let object = ObjectRef {
    kind,
    name: object.name.clone(),
    namespace: object.namespace.clone(),
  };
  item.opens(move |cx| services::open_object(&object, DetailTab::Info, cx))
}

fn open_roll_back(release: &HelmRelease, window: &mut Window, cx: &mut App) {
  let revisions = release
    .history
    .iter()
    .rev()
    .skip(1)
    .map(|revision| revision.number.to_string());
  let revision = Field::text("revision", "Revision")
    .hint("What it was then becomes a new revision.")
    .value(release.previous().map(|number| number.to_string()).unwrap_or_default())
    .suggest(revisions);
  let read = |read: &mut Reader<'_>| {
    read.required("revision");
    read.number("revision", 1..=u32::MAX).unwrap_or_default()
  };
  let (namespace, name) = (release.namespace.clone(), release.name.clone());
  let pages = vec![Page::new("Revision", vec![("Go back to", vec![revision])])];
  FormDialog::new(format!("Roll back {name}"), "Roll back", pages).open(
    read,
    move |revision, _, _, cx| services::roll_back(namespace.clone(), name.clone(), revision, cx),
    window,
    cx,
  );
}

impl Resource for HelmRelease {
  const NOUN: Noun = Noun {
    one: "Helm release",
    many: "Helm releases",
  };
  const ICON: AppIcon = AppIcon::Compose;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 220.),
    ColumnSpec::new("status", "Status", 130.),
    ColumnSpec::new("chart", "Chart", 200.).secondary(),
    ColumnSpec::new("version", "App version", 120.).secondary(),
    ColumnSpec::new("revision", "Revision", 100.).secondary(),
    ColumnSpec::new("namespace", "Namespace", 150.).secondary(),
    ColumnSpec::new("updated", "Updated", 100.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info, DetailTab::Values, DetailTab::Manifest];

  fn id(&self) -> SharedString {
    format!("{}/{}", self.namespace, self.name).into()
  }

  fn title(&self) -> SharedString {
    self.name.clone().into()
  }

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      "name" => Cell::Name(self.title()),
      "status" => {
        let (label, tone) = status(self.status());
        Cell::Status(label, tone)
      }
      "chart" => Cell::text(format!("{} {}", self.chart, self.chart_version)),
      "version" => Cell::text(self.app_version.clone()),
      "revision" => Cell::Ranked(self.revision().to_string().into(), self.revision().into()),
      "namespace" => Cell::text(self.namespace.clone()),
      _ => Cell::Ranked(self.updated.to_string().into(), self.updated.seconds()),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some(status(HelmRelease::status(self)))
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    let last = Item::of_tone(status(HelmRelease::status(self)).1, self.outcome.clone());
    let history = self.history.iter().rev().map(|revision| {
      let (label, tone) = status(&revision.status);
      let created = revision.created.map(format_local).unwrap_or_default();
      Item::of_tone(tone, format!("Revision {}", revision.number))
        .detail(created)
        .badge(label, tone)
    });
    let mut sections = vec![
      Section::Facts(vec![
        Fact::new("Chart", format!("{} {}", self.chart, self.chart_version)),
        Fact::optional("About", Some(self.description.clone())),
        Fact::optional("App version", Some(self.app_version.clone())),
        Fact::new("Namespace", self.namespace.clone()),
        Fact::new("Updated", format!("{} ago", self.updated)),
      ]),
      Section::Items("Last change", vec![last.more(self.notes.clone(), false)]),
      Section::Items("Objects", self.objects.iter().map(object_item).collect()),
    ];
    if self.history.len() > 1 {
      sections.push(Section::Items("History", history.collect()));
    }
    sections
  }

  fn actions(&self, _cx: &App) -> Vec<Action> {
    let mut actions = Vec::new();
    if self.history.len() > 1 {
      let release = self.clone();
      actions.push(
        Action::new("Roll back…", AppIcon::Restart, move |window, cx| {
          open_roll_back(&release, window, cx);
        })
        .prominent(),
      );
    }
    let copied = self.name.clone();
    actions.push(Action::new("Copy name", AppIcon::Copy, move |_, cx| {
      cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
    }));
    let (namespace, name) = (self.namespace.clone(), self.name.clone());
    actions.push(
      Action::new("Uninstall…", AppIcon::Trash, move |window, cx| {
        Destructive::UninstallRelease {
          namespace: namespace.clone(),
          name: name.clone(),
        }
        .request(window, cx);
      })
      .destructive(),
    );
    actions
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    let release = self.clone();
    match tab {
      DetailTab::Values => Some(TextPane::open(
        "yaml",
        move |cx| services::release_values(&release, cx),
        window,
        cx,
      )),
      DetailTab::Manifest => Some(TextPane::open(
        "yaml",
        move |cx| services::release_manifest(&release, cx),
        window,
        cx,
      )),
      _ => None,
    }
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).releases.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).releases_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_releases(cx);
  }

  fn render_failure(error: &str, cx: &App) -> AnyElement {
    let retry = |_: &ClickEvent, _: &mut Window, cx: &mut App| Self::refresh(cx);
    render_k8s_error(Self::NOUN.many, error, retry, cx).into_any_element()
  }

  fn render_empty(cx: &App) -> Option<AnyElement> {
    let hint = "What you install with Helm shows up here, with its values and history.";
    Some(message(Icon::new(IconName::Inbox), "No Helm releases", hint, cx).into_any_element())
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Release(id) => Some(id.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |release| Selection::Release(release.id().to_string()));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::ReleasesUpdated
        | StateChanged::SelectionChanged
        | StateChanged::ViewChanged
        | StateChanged::KubeContextSwitched
    )
  }
}
