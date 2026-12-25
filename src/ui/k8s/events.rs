use dockside_core::kubernetes::{EventInfo, K8sKind};
use gpui_kit::{AnyElement, App, ClickEvent, IntoElement, SharedString, Window};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, LoadState, ObjectRef, Selection, StateChanged, docker_state};
use crate::ui::components::{Tone, render_k8s_error};
use crate::ui::resource::{Action, Cell, ColumnSpec, Fact, Noun, Pane, Resource, Section};

/// Opens what the event is about, if Dockside has a page for it.
fn subject(event: &EventInfo) -> Option<Action> {
  if event.object_kind == "Node" {
    let name = event.object_name.clone();
    return Some(Action::new("Open node", AppIcon::Machine, move |_, cx| {
      services::open_node(&name, cx);
    }));
  }
  let kind = K8sKind::ALL
    .into_iter()
    .find(|kind| kind.api_name() == event.object_kind)?;
  let object = ObjectRef {
    kind,
    name: event.object_name.clone(),
    namespace: event.namespace.clone(),
  };
  Some(Action::new(
    format!("Open {}", kind.noun()),
    AppIcon::Pod,
    move |_, cx| services::open_object(&object, DetailTab::Info, cx),
  ))
}

impl Resource for EventInfo {
  const NOUN: Noun = Noun {
    one: "event",
    many: "events",
  };
  const ICON: AppIcon = AppIcon::Activity;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("message", "Message", 300.),
    ColumnSpec::new("reason", "Reason", 170.),
    ColumnSpec::new("object", "About", 230.).secondary(),
    ColumnSpec::new("namespace", "Namespace", 120.).secondary(),
    ColumnSpec::new("count", "Times", 70.).secondary(),
    ColumnSpec::new("age", "Last seen", 100.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info];

  fn id(&self) -> SharedString {
    self.id.clone().into()
  }

  fn title(&self) -> SharedString {
    self.reason.clone().into()
  }

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    match column {
      "message" => Cell::Name(self.message.clone().into()),
      "reason" => {
        let (_, tone) = self.status().unwrap_or_default();
        Cell::Status(self.reason.clone().into(), tone)
      }
      "object" => Cell::text(format!("{} {}", self.object_kind, self.object_name)),
      "namespace" => Cell::text(self.namespace.clone()),
      "count" => Cell::Ranked(self.count.to_string().into(), self.count.into()),
      _ => Cell::Ranked(self.age.to_string().into(), self.age.seconds()),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some(if self.event_type == "Warning" {
      ("Warning".into(), Tone::Warning)
    } else {
      ("Normal".into(), Tone::Neutral)
    })
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    vec![Section::Facts(vec![
      Fact::new("Message", self.message.clone()),
      Fact::new("About", format!("{} {}", self.object_kind, self.object_name)),
      Fact::optional("Namespace", Some(self.namespace.clone())),
      Fact::new("Times", self.count.to_string()),
      Fact::new("Last seen", format!("{} ago", self.age)),
    ])]
  }

  fn actions(&self, _cx: &App) -> Vec<Action> {
    let mut actions: Vec<Action> = subject(self).map(Action::prominent).into_iter().collect();
    let message = self.message.clone();
    actions.push(Action::new("Copy message", AppIcon::Copy, move |_, cx| {
      cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(message.clone()));
    }));
    actions
  }

  fn collection_note(cx: &App) -> Option<String> {
    let events = &docker_state(cx).read(cx).events;
    match events.iter().filter(|event| event.event_type == "Warning").count() {
      0 => None,
      1 => Some("1 warning".to_string()),
      n => Some(format!("{n} warnings")),
    }
  }

  fn pane(&self, _tab: DetailTab, _window: &mut Window, _cx: &mut App) -> Option<Pane> {
    None
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).events.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).events_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_events(cx);
  }

  fn render_failure(error: &str, cx: &App) -> AnyElement {
    let retry = |_: &ClickEvent, _: &mut Window, cx: &mut App| Self::refresh(cx);
    render_k8s_error(Self::NOUN.many, error, retry, cx).into_any_element()
  }

  fn poll(cx: &mut App) {
    services::refresh_events(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Event(id) => Some(id.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |event| Selection::Event(event.id.clone()));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::EventsUpdated
        | StateChanged::SelectionChanged
        | StateChanged::ViewChanged
        | StateChanged::KubeContextSwitched
    )
  }

  fn take_requested_tab(&self, _cx: &mut App) -> Option<DetailTab> {
    None
  }
}
