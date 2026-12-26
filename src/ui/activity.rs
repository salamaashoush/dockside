//! What uses this engine and its cluster right now.

use std::time::Duration;

use dockside_core::docker::{ContainerInfo, format_bytes, format_rate};
use dockside_core::kubernetes::PodInfo;
use gpui_kit::component::ActiveTheme;
use gpui_kit::{AnyElement, App, SharedString, Window, div, prelude::*};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, LoadState, Selection, StateChanged, UsageTotal, docker_state, settings_state};
use crate::ui::components::Tone;
use crate::ui::resource::{Action, Cell, ColumnSpec, History, Noun, Pane, Resource, Section, stat_card, stat_cards};

/// Something that runs. Its details are those of its own page.
#[derive(Clone)]
pub enum Consumer {
  Container(ContainerInfo),
  Pod(PodInfo),
}

struct Usage {
  /// Of one processor.
  cpu_percent: Option<f64>,
  memory: u64,
  network: Option<f64>,
  disk: Option<f64>,
}

/// Call the same thing on whatever this is.
macro_rules! delegate {
  ($self:ident, $item:ident => $call:expr) => {
    match $self {
      Consumer::Container($item) => $call,
      Consumer::Pod($item) => $call,
    }
  };
}

impl Consumer {
  fn usage(&self, cx: &App) -> Option<Usage> {
    let state = docker_state(cx).read(cx);
    match self {
      Self::Container(container) => state.container_usage.get(&container.id).map(|usage| Usage {
        cpu_percent: usage.cpu_percent,
        memory: usage.memory,
        network: usage.network,
        disk: usage.disk,
      }),
      Self::Pod(pod) => state
        .pod_usage(&pod.namespace, &pod.name)
        .map(|(millicores, memory)| Usage {
          cpu_percent: Some(millicores / 10.),
          memory,
          // The cluster doesn't measure these.
          network: None,
          disk: None,
        }),
    }
  }
}

fn ranked(value: Option<f64>, format: impl Fn(f64) -> String) -> Cell {
  match value {
    #[allow(clippy::cast_possible_truncation, reason = "tenths are enough to sort by")]
    Some(value) => Cell::Ranked(format(value).into(), (value * 10.) as i64),
    None => Cell::Ranked(SharedString::default(), -1),
  }
}

impl Resource for Consumer {
  const NOUN: Noun = Noun {
    one: "running item",
    many: "running items",
  };
  const ICON: AppIcon = AppIcon::Activity;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 300.),
    ColumnSpec::new("cpu", "CPU", 90.),
    ColumnSpec::new("memory", "Memory", 110.).secondary(),
    ColumnSpec::new("network", "Network", 120.).secondary(),
    ColumnSpec::new("disk", "Disk", 120.).secondary(),
    ColumnSpec::new("kind", "Kind", 110.).secondary(),
    ColumnSpec::new("status", "Status", 130.).secondary(),
  ];
  const TABS: &'static [DetailTab] = <ContainerInfo as Resource>::TABS;

  fn id(&self) -> SharedString {
    delegate!(self, item => Resource::id(item))
  }

  fn tabs(&self) -> &'static [DetailTab] {
    delegate!(self, item => Resource::tabs(item))
  }

  fn title(&self) -> SharedString {
    delegate!(self, item => Resource::title(item))
  }

  fn cell(&self, column: &'static str, cx: &App) -> Cell {
    let usage = self.usage(cx);
    match column {
      "name" => Cell::Name(self.title()),
      "kind" => Cell::text(match self {
        Self::Container(_) => "Container",
        Self::Pod(_) => "Pod",
      }),
      "status" => {
        let (label, tone) = Resource::status(self).unwrap_or_default();
        Cell::Status(label, tone)
      }
      "cpu" => ranked(usage.and_then(|usage| usage.cpu_percent), |cpu| format!("{cpu:.1}%")),
      "network" => ranked(usage.and_then(|usage| usage.network), format_rate),
      "disk" => ranked(usage.and_then(|usage| usage.disk), format_rate),
      _ => match usage {
        Some(usage) => Cell::Ranked(
          format_bytes(usage.memory).into(),
          i64::try_from(usage.memory).unwrap_or(i64::MAX),
        ),
        None => Cell::Ranked(SharedString::default(), -1),
      },
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    delegate!(self, item => Resource::status(item))
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    delegate!(self, item => Resource::sections(item, cx))
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    delegate!(self, item => Resource::actions(item, cx))
  }

  fn opened(&self, cx: &mut App) {
    delegate!(self, item => Resource::opened(item, cx));
  }

  fn poll(cx: &mut App) {
    services::refresh_container_usage(cx);
    if settings_state(cx).read(cx).settings.kubernetes_enabled {
      services::refresh_pod_metrics(cx);
    }
  }

  fn poll_interval(cx: &App) -> Duration {
    let seconds = settings_state(cx).read(cx).settings.stats_refresh_interval;
    Duration::from_secs(seconds.max(1))
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    delegate!(self, item => Resource::pane(item, tab, window, cx))
  }

  /// The busiest first. A pod stands for its containers.
  fn all(cx: &App) -> Vec<Self> {
    let state = docker_state(cx).read(cx);
    let pods = state.pods.iter().filter(|pod| pod.status == "Running");
    let pods: Vec<Self> = pods.cloned().map(Self::Pod).collect();
    let containers = state.containers.iter();
    let containers = containers.filter(|item| item.state.is_running() && (pods.is_empty() || !item.is_kubernetes()));
    let mut all: Vec<Self> = containers.cloned().map(Self::Container).collect();
    all.extend(pods);
    let cpu = |item: &Self| item.usage(cx).and_then(|usage| usage.cpu_percent).unwrap_or(0.);
    all.sort_by(|a, b| cpu(b).total_cmp(&cpu(a)));
    all
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).containers_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_containers(cx);
    Self::poll(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    <ContainerInfo as Resource>::selected_id(cx).or_else(|| <PodInfo as Resource>::selected_id(cx))
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    match selected {
      Some(Self::Container(container)) => Resource::select(Some(container), cx),
      Some(Self::Pod(pod)) => Resource::select(Some(pod), cx),
      None => services::set_selection(Selection::None, cx),
    }
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    <ContainerInfo as Resource>::is_affected_by(event) || <PodInfo as Resource>::is_affected_by(event)
  }

  fn take_requested_tab(&self, cx: &mut App) -> Option<DetailTab> {
    delegate!(self, item => Resource::take_requested_tab(item, cx))
  }
}

/// What all containers use together, and how that changed.
pub fn usage_cards(cx: &App) -> gpui_kit::Div {
  let state = docker_state(cx).read(cx);
  let totals = &state.usage_totals;
  let now = totals.back().copied();
  let history = |pick: fn(&UsageTotal) -> f64, ceiling: Option<f64>| History::of(totals.iter().map(pick), ceiling);
  let measured = |text: Option<String>| text.unwrap_or_else(|| "Measuring…".to_string());
  let host = state.docker_info.as_ref();
  let processors = host.map(|host| host.cpus);
  let memory = host.map(|host| host.memory).filter(|memory| *memory > 0);
  #[allow(clippy::cast_precision_loss, reason = "plotted and rounded")]
  let as_f64 = |bytes: u64| bytes as f64;
  let share = memory
    .zip(now)
    .map(|(memory, now)| as_f64(now.memory) / as_f64(memory) * 100.);
  let color = cx.theme().primary;
  stat_cards()
    .child(stat_card(
      "CPU",
      measured(now.map(|now| format!("{:.1}%", now.cpu_percent))),
      processors.map_or_else(String::new, |count| format!("{count} processors make {}%", count * 100)),
      &history(
        |total| total.cpu_percent,
        processors.map(|count| f64::from(count) * 100.),
      ),
      color,
      cx,
    ))
    .child(stat_card(
      "Memory",
      measured(now.map(|now| format_bytes(now.memory))),
      memory.zip(share).map_or_else(String::new, |(memory, share)| {
        format!("{share:.0}% of {}", format_bytes(memory))
      }),
      &history(
        #[allow(clippy::cast_precision_loss, reason = "plotted")]
        |total| total.memory as f64,
        memory.map(as_f64),
      ),
      color,
      cx,
    ))
    .child(stat_card(
      "Network",
      measured(now.map(|now| format_rate(now.network))),
      "In and out".to_string(),
      &history(|total| total.network, None),
      color,
      cx,
    ))
    .child(stat_card(
      "Disk",
      measured(now.map(|now| format_rate(now.disk))),
      "Read and written".to_string(),
      &history(|total| total.disk, None),
      color,
      cx,
    ))
}

pub fn above(cx: &App) -> AnyElement {
  div()
    .p_4()
    .border_b_1()
    .border_color(cx.theme().border)
    .child(usage_cards(cx))
    .into_any_element()
}
