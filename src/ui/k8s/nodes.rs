use std::rc::Rc;

use dockside_core::kubernetes::{NodeInfo, parse_cpu_millicores, parse_mem_bytes};
use gpui_kit::component::IconName;
use gpui_kit::{AnyElement, App, ClickEvent, IntoElement, SharedString, Window};

use super::node_tags::{NodeTagsPane, Tags};
use super::pods::format_cpu;
use super::related::{EventsPane, RelatedPane, pods_on};
use crate::assets::AppIcon;
use crate::services;
use crate::state::{DetailTab, FavoriteRef, LoadState, Selection, StateChanged, docker_state};
use crate::ui::components::{Tone, render_k8s_error};
use crate::ui::destructive::Destructive;
use crate::ui::resource::{
  Action, Cell, ColumnSpec, Create, Fact, Item, Noun, Pane, Resource, Section, YamlPane, YamlSource,
};

/// Used and total, with how full that is in tenths of a percent.
struct Usage {
  text: String,
  fullness: i64,
}

#[allow(
  clippy::cast_possible_truncation,
  clippy::cast_precision_loss,
  reason = "shown to one decimal"
)]
fn usage(used: f64, capacity: f64, show: impl Fn(f64) -> String) -> Usage {
  let fullness = if capacity > 0. { used / capacity * 1000. } else { 0. };
  Usage {
    text: format!("{} of {} ({:.0}%)", show(used), show(capacity), fullness / 10.),
    fullness: fullness as i64,
  }
}

/// CPU and memory, when the cluster measures them.
#[allow(
  clippy::cast_possible_truncation,
  clippy::cast_precision_loss,
  clippy::cast_sign_loss,
  reason = "sizes are shown to one decimal"
)]
fn node_usage(node: &NodeInfo, cx: &App) -> Option<(Usage, Usage)> {
  let (cpu, memory) = docker_state(cx).read(cx).node_usage(&node.name)?;
  Some((
    usage(
      parse_cpu_millicores(cpu),
      parse_cpu_millicores(&node.cpu_capacity),
      format_cpu,
    ),
    usage(
      parse_mem_bytes(memory) as f64,
      parse_mem_bytes(&node.mem_capacity) as f64,
      |bytes| bytesize::ByteSize(bytes as u64).to_string(),
    ),
  ))
}

/// Memory as the cluster words it, such as `4013504Ki`, in readable units.
fn memory(quantity: &str) -> String {
  bytesize::ByteSize(parse_mem_bytes(quantity)).to_string()
}

fn roles(node: &NodeInfo) -> String {
  if node.roles.is_empty() {
    "worker".to_string()
  } else {
    node.roles.join(", ")
  }
}

impl Resource for NodeInfo {
  const NOUN: Noun = Noun {
    one: "node",
    many: "nodes",
  };
  const ICON: AppIcon = AppIcon::Machine;
  const COLUMNS: &'static [ColumnSpec] = &[
    ColumnSpec::new("name", "Name", 200.),
    ColumnSpec::new("status", "Status", 120.),
    ColumnSpec::new("roles", "Roles", 130.).secondary(),
    ColumnSpec::new("cpu", "CPU", 170.).secondary(),
    ColumnSpec::new("memory", "Memory", 200.).secondary(),
    ColumnSpec::new("version", "Version", 120.).secondary(),
    ColumnSpec::new("age", "Age", 70.).secondary(),
  ];
  const TABS: &'static [DetailTab] = &[
    DetailTab::Info,
    DetailTab::Pods,
    DetailTab::Labels,
    DetailTab::Taints,
    DetailTab::Yaml,
    DetailTab::Events,
  ];
  const CREATE: Option<Create> = Some(Create {
    label: "Add node…",
    open: super::join_dialog::open_add_node_dialog,
  });

  fn id(&self) -> SharedString {
    self.name.clone().into()
  }

  fn title(&self) -> SharedString {
    self.name.clone().into()
  }

  fn cell(&self, column: &'static str, cx: &App) -> Cell {
    let measured = |usage: Option<Usage>| match usage {
      Some(usage) => Cell::Ranked(usage.text.into(), usage.fullness),
      None => Cell::Ranked(SharedString::default(), -1),
    };
    match column {
      "name" => Cell::Name(self.name.clone().into()),
      "status" => {
        let (label, tone) = self.status().unwrap_or_default();
        Cell::Status(label, tone)
      }
      "roles" => Cell::text(roles(self)),
      "cpu" => measured(node_usage(self, cx).map(|(cpu, _)| cpu)),
      "memory" => measured(node_usage(self, cx).map(|(_, memory)| memory)),
      "version" => Cell::text(self.version.clone()),
      _ => Cell::Ranked(self.age.to_string().into(), self.age.seconds()),
    }
  }

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some(if self.status != "Ready" {
      ("Not ready".into(), Tone::Danger)
    } else if self.unschedulable {
      ("Cordoned".into(), Tone::Warning)
    } else {
      ("Ready".into(), Tone::Success)
    })
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    let (cpu, mem) = node_usage(self, cx).unzip();
    let conditions = self.conditions.iter().map(|condition| {
      // Every condition but this one names a problem.
      let is_fine = (condition.type_ == "Ready") == (condition.status == "True");
      let tone = if is_fine { Tone::Success } else { Tone::Danger };
      Item::of_tone(tone, condition.type_.clone())
        .detail(condition.message.clone())
        .badge(condition.status.clone(), tone)
    });
    let part = |usage: Option<Usage>, all: String| usage.map_or(all, |usage| usage.text);
    let tiles = vec![
      (
        "CPU",
        part(cpu, format!("{} cores", self.cpu_capacity)).into(),
        Tone::Neutral,
      ),
      ("Memory", part(mem, memory(&self.mem_capacity)).into(), Tone::Neutral),
    ];
    vec![
      Section::Tiles("", tiles),
      Section::Facts(vec![
        Fact::new("Roles", roles(self)),
        Fact::new(
          "New pods",
          if self.unschedulable {
            "Not accepted, the node is cordoned"
          } else {
            "Accepted"
          },
        ),
        Fact::new(
          "For pods",
          format!(
            "{} cores, {}, up to {} pods",
            self.cpu_allocatable,
            memory(&self.mem_allocatable),
            self.pods_allocatable
          ),
        ),
        Fact::new("Version", self.version.clone()),
        Fact::new("System", format!("{} {}, {}", self.os, self.arch, self.kernel_version)),
        Fact::new("Runtime", self.container_runtime.clone()),
        Fact::optional("Address", self.internal_ip.clone()),
        Fact::optional("Pod addresses", self.pod_cidr.clone()),
        Fact::new("Age", self.age.to_string()),
      ]),
      Section::Items("Conditions", conditions.collect()),
    ]
  }

  fn actions(&self, cx: &App) -> Vec<Action> {
    let name = self.name.clone();
    let schedule = if self.unschedulable {
      Action::new("Uncordon", IconName::Check, move |_, cx| {
        services::uncordon_node(name.clone(), cx);
      })
    } else {
      Action::new("Cordon", AppIcon::Pause, move |_, cx| {
        services::cordon_node(name.clone(), cx);
      })
    };
    let favorite = FavoriteRef::Node {
      name: self.name.clone(),
    };
    let pin = if services::is_favorite(&favorite, cx) {
      "Unpin from dashboard"
    } else {
      "Pin to dashboard"
    };
    let (copied, drained) = (self.name.clone(), self.name.clone());
    vec![
      schedule.prominent(),
      Action::new("Copy name", AppIcon::Copy, move |_, cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copied.clone()));
      }),
      Action::new(pin, IconName::Star, move |_, cx| {
        services::toggle_favorite(favorite.clone(), cx);
      }),
      Action::new("Drain…", AppIcon::Trash, move |window, cx| {
        Destructive::DrainNode { name: drained.clone() }.request(window, cx);
      })
      .destructive(),
    ]
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    let name = self.name.clone();
    match tab {
      DetailTab::Pods => Some(RelatedPane::open("pods", pods_on(name), cx)),
      DetailTab::Labels => Some(NodeTagsPane::open(name, Tags::Labels, window, cx)),
      DetailTab::Taints => Some(NodeTagsPane::open(name, Tags::Taints, window, cx)),
      DetailTab::Events => Some(EventsPane::open("Node", name, None, cx)),
      DetailTab::Yaml => {
        let saved = name.clone();
        let source = YamlSource {
          load: Rc::new(move |cx| services::node_yaml(name.clone(), cx)),
          save: Rc::new(move |yaml, on_finish, cx| services::apply_node_yaml(&saved, yaml, on_finish, cx)),
          unchanged: "Matches the cluster",
          apply: "Apply",
        };
        Some(YamlPane::open(source, window, cx))
      }
      _ => None,
    }
  }

  fn all(cx: &App) -> Vec<Self> {
    docker_state(cx).read(cx).nodes.clone()
  }

  fn load_state(cx: &App) -> LoadState {
    docker_state(cx).read(cx).nodes_state.clone()
  }

  fn refresh(cx: &mut App) {
    services::refresh_nodes(cx);
    services::refresh_node_metrics(cx);
  }

  fn render_failure(error: &str, cx: &App) -> AnyElement {
    let retry = |_: &ClickEvent, _: &mut Window, cx: &mut App| Self::refresh(cx);
    render_k8s_error(Self::NOUN.many, error, retry, cx).into_any_element()
  }

  fn poll(cx: &mut App) {
    services::refresh_node_metrics(cx);
  }

  fn selected_id(cx: &App) -> Option<SharedString> {
    match &docker_state(cx).read(cx).selection {
      Selection::Node(name) => Some(name.clone().into()),
      _ => None,
    }
  }

  fn select(selected: Option<&Self>, cx: &mut App) {
    let selection = selected.map_or(Selection::None, |node| Selection::Node(node.name.clone()));
    services::set_selection(selection, cx);
  }

  fn is_affected_by(event: &StateChanged) -> bool {
    matches!(
      event,
      StateChanged::NodesUpdated
        | StateChanged::NodeMetricsUpdated
        | StateChanged::SelectionChanged
        | StateChanged::ViewChanged
        | StateChanged::KubeContextSwitched
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn usage_says_how_full_the_node_is() {
    let half = usage(1000., 2000., format_cpu);
    assert_eq!(half.text, "1.0 cores of 2.0 cores (50%)");
    assert_eq!(half.fullness, 500);
    assert_eq!(usage(5., 0., format_cpu).fullness, 0);
  }

  #[test]
  fn memory_is_shown_in_readable_units() {
    assert_eq!(memory("4194304Ki"), "4.0 GiB");
  }
}
