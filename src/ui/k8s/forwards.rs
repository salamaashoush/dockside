use std::net::SocketAddr;
use std::time::Duration;

use dockside_core::kubernetes::NamedPort;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::{AnyElement, App, ClipboardItem, IntoElement, SharedString, Window};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, Forward, LoadState, ObjectRef, Selection, StateChanged, docker_state};
use crate::ui::components::Tone;
use crate::ui::prompt::{Field, ask};
use crate::ui::resource::{Action, BulkAction, Cell, ColumnSpec, Fact, Noun, Pane, Resource, Section, message};

fn url(address: SocketAddr) -> String {
  format!("http://localhost:{}", address.port())
}

/// Such as `80 (http), 9090`.
fn describe(ports: &[NamedPort]) -> String {
  let ports = ports.iter().map(|(port, name)| match name {
    Some(name) => format!("{port} ({name})"),
    None => port.to_string(),
  });
  ports.collect::<Vec<_>>().join(", ")
}

fn ask_for_ports(object: ObjectRef, ports: &[NamedPort], window: &mut Window, cx: &mut App) {
  let first = ports.first().map(|(port, _)| port.to_string()).unwrap_or_default();
  let hint = if ports.is_empty() {
    "It doesn't say which ports it has.".to_string()
  } else {
    format!("It has {}.", describe(ports))
  };
  let fields = vec![
    Field::new("Port in the cluster", &first, window, cx).hint(hint),
    Field::new("Port on this computer", "", window, cx)
      .placeholder("The same, or any that is free", window, cx)
      .hint("Only programs on this computer can use it."),
  ];
  let title = format!("Forward a port of {}", object.name);
  let submit = move |values: Vec<String>, _: &mut Window, cx: &mut App| {
    let port = |text: &str| text.parse::<u16>().ok().filter(|port| *port > 0);
    let local = values[1].as_str();
    match (port(&values[0]), local.is_empty(), port(local)) {
      (Some(remote), true, _) => services::start_forward(object.clone(), remote, None, cx),
      (Some(remote), _, Some(local)) => services::start_forward(object.clone(), remote, Some(local), cx),
      _ => services::report_failure("A port is a number from 1 to 65535".into(), cx),
    }
  };
  ask(title, "Forward", fields, submit, window, cx);
}

pub(super) fn forward_action(object: &ObjectRef) -> Action {
  let object = object.clone();
  Action::new("Forward a port…", IconName::ArrowRight, move |window, cx| {
    let object = object.clone();
    let ports = services::ports_of(&object, cx);
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
      // The user may still know one.
      let ports = ports.await.unwrap_or_default();
      let _ = handle.update(cx, |_, window, cx| ask_for_ports(object, &ports, window, cx));
    })
    .detach();
  })
}

impl Resource for Forward {
  const NOUN: Noun = Noun {
    one: "port forward",
    many: "port forwards",
  };
  const ICON: AppIcon = AppIcon::Service;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 180.),
    ColumnSpec::new("address", "Address", 150.),
    ColumnSpec::new("status", "Status", 130.).secondary(),
    ColumnSpec::new("port", "Leads to port", 120.).secondary(),
    ColumnSpec::new("kind", "Kind", 110.).secondary(),
    ColumnSpec::new("namespace", "Namespace", 110.).secondary(),
    ColumnSpec::new("cluster", "Cluster", 170.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[DetailTab::Info];

  fn id(&self) -> SharedString {
    self.id.to_string().into()
  }

  fn title(&self) -> SharedString {
    self.object.name.clone().into()
  }

  fn cell(&self, column: &'static str, _cx: &App) -> Cell {
    let address = self.connection.address();
    match column {
      "name" => Cell::Name(self.title()),
      "address" => Cell::Link(format!("localhost:{}", address.port()).into(), url(address).into()),
      "status" => {
        let (label, tone) = self.status().unwrap_or_default();
        Cell::Status(label, tone)
      }
      "port" => Cell::Ranked(self.port.to_string().into(), self.port.into()),
      "kind" => Cell::text(self.object.kind.noun()),
      "namespace" => Cell::text(self.object.namespace.clone()),
      _ => Cell::text(self.cluster.clone()),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some(match (self.connection.open_connections(), self.connection.error()) {
      (0, Some(_)) => ("Failing".into(), Tone::Danger),
      (0, None) => ("Waiting".into(), Tone::Neutral),
      (1, _) => ("1 connection".into(), Tone::Success),
      (open, _) => (format!("{open} connections").into(), Tone::Success),
    })
  }

  fn sections(&self, _cx: &App) -> Vec<Section> {
    vec![Section::Facts(vec![
      {
        let address = url(self.connection.address());
        Fact::new("Address", address.clone()).opens(move |cx| cx.open_url(&address))
      },
      Fact::new(
        "Leads to",
        format!("port {} of {} {}", self.port, self.object.kind.noun(), self.object.name),
      ),
      Fact::new("Namespace", self.object.namespace.clone()),
      Fact::optional("Cluster", Some(self.cluster.clone())),
      Fact::optional("Last problem", self.connection.error()),
    ])]
  }

  fn actions(&self, _cx: &App) -> Vec<Action> {
    let address = url(self.connection.address());
    let copied = address.clone();
    let (object, id) = (self.object.clone(), self.id);
    vec![
      Action::new("Open in browser", IconName::ExternalLink, move |_, cx| {
        cx.open_url(&address);
      })
      .prominent(),
      Action::new("Copy address", AppIcon::Copy, move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
      }),
      Action::new(
        format!("Show the {}", self.object.kind.noun()),
        AppIcon::Pod,
        move |_, cx| {
          services::open_object(&object, DetailTab::Info, cx);
        },
      ),
      Action::new("Stop", AppIcon::Stop, move |_, cx| services::stop_forwards(&[id], cx)).prominent(),
    ]
  }

  fn bulk_actions() -> Vec<BulkAction> {
    vec![BulkAction::new("Stop", AppIcon::Stop, |ids, _, cx| {
      let ids: Vec<u64> = ids.iter().filter_map(|id| id.parse().ok()).collect();
      services::stop_forwards(&ids, cx);
    })]
  }

  fn pane(&self, _: DetailTab, _: &mut Window, _: &mut App) -> Option<Pane> {
    None
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).forwards.clone()
  }

  fn load_state(_: &App) -> LoadState {
    LoadState::Loaded
  }

  fn refresh(cx: &mut App) {
    docker_state(cx).update(cx, |_, cx| cx.emit(StateChanged::ForwardsUpdated));
  }

  fn poll(cx: &mut App) {
    Self::refresh(cx);
  }

  fn poll_interval(_: &App) -> Duration {
    Duration::from_secs(2)
  }

  fn render_empty(cx: &App) -> Option<AnyElement> {
    let hint = "Choose “Forward a port…” on a pod, service or workload to reach it from this computer.";
    Some(message(Icon::new(Self::ICON), "No ports are forwarded", hint.to_string(), cx).into_any_element())
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Forward(id) => Some(id.to_string().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |forward| Selection::Forward(forward.id));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::ForwardsUpdated | StateChanged::SelectionChanged | StateChanged::ViewChanged
    )
  }
}
