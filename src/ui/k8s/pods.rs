use std::rc::Rc;

use dockside_core::kubernetes::{K8sKind, PodInfo, PodPhase};
use gpui_kit::{App, SharedString, Window};

use super::forwards::forward_action;
use super::{ObjectScreen, age_column, name_column, namespace_column, status_column};
use crate::assets::AppIcon;
use crate::services::{self, LogSource};
use crate::state::{DetailTab, ObjectRef, docker_state};
use crate::terminal::TerminalSessionType;
use crate::ui::components::Tone;
use crate::ui::destructive::Destructive;
use crate::ui::resource::{
  Action, Cell, ColumnSpec, Fact, Item, LogRequest, LogsPane, Noun, Pane, Section, ShellPane, StartShell, TextPane,
};

pub(super) fn pod_tone(pod: &PodInfo) -> Tone {
  match pod.status.as_str() {
    "Running" => Tone::Success,
    "Completed" => Tone::Neutral,
    "Pending" | "ContainerCreating" | "PodInitializing" | "Terminating" | "Not ready" | "Unknown" => Tone::Warning,
    // Everything else is a reason something went wrong.
    _ => Tone::Danger,
  }
}

pub(super) fn format_cpu(millicores: f64) -> String {
  if millicores >= 1000. {
    format!("{:.1} cores", millicores / 1000.)
  } else {
    format!("{millicores:.0}m")
  }
}

/// CPU in millicores and memory in bytes, when the cluster measures them.
fn usage(pod: &PodInfo, cx: &App) -> Option<(f64, u64)> {
  docker_state(cx).read(cx).pod_usage(&pod.namespace, &pod.name)
}

fn claims(pod: &PodInfo) -> Vec<Item> {
  let claim = |name: &String| {
    let object = ObjectRef {
      kind: K8sKind::Pvc,
      name: name.clone(),
      namespace: pod.namespace.clone(),
    };
    Item::new(AppIcon::Volume, name.clone()).opens(move |cx| services::open_object(&object, DetailTab::Info, cx))
  };
  pod.pvc_claims.iter().map(claim).collect()
}

impl ObjectScreen for PodInfo {
  const NOUN: Noun = Noun {
    one: "pod",
    many: "pods",
  };
  const ICON: AppIcon = AppIcon::Pod;
  const COLUMNS: &'static [ColumnSpec] = &[
    name_column(),
    status_column(),
    namespace_column(),
    ColumnSpec::new("ready", "Ready", 80.).secondary(),
    ColumnSpec::new("restarts", "Restarts", 95.).secondary(),
    ColumnSpec::new("cpu", "CPU", 80.).secondary(),
    ColumnSpec::new("memory", "Memory", 95.).secondary(),
    age_column(),
  ];
  const TABS: &'static [DetailTab] = &[
    DetailTab::Info,
    DetailTab::Logs,
    DetailTab::Terminal,
    DetailTab::Describe,
    DetailTab::Yaml,
    DetailTab::Events,
  ];

  fn status(&self) -> Option<(SharedString, Tone)> {
    Some((self.status.clone().into(), pod_tone(self)))
  }

  fn cell(&self, column: &'static str, cx: &App) -> Cell {
    match column {
      "ready" => Cell::text(self.ready.clone()),
      "restarts" => Cell::Ranked(self.restarts.to_string().into(), self.restarts.into()),
      "cpu" => match usage(self, cx) {
        #[allow(clippy::cast_possible_truncation, reason = "whole millicores are enough to sort by")]
        Some((cpu, _)) => Cell::Ranked(format_cpu(cpu).into(), cpu as i64),
        None => Cell::Ranked(SharedString::default(), -1),
      },
      _ => match usage(self, cx) {
        Some((_, memory)) => Cell::Ranked(
          bytesize::ByteSize(memory).to_string().into(),
          i64::try_from(memory).unwrap_or(i64::MAX),
        ),
        None => Cell::Ranked(SharedString::default(), -1),
      },
    }
  }

  fn facts(&self) -> Vec<Fact> {
    vec![
      match self.node.clone() {
        Some(node) => Fact::new("Node", node.clone()).opens(move |cx| services::open_node(&node, cx)),
        None => Fact::optional("Node", None::<String>),
      },
      Fact::optional("IP", self.ip.clone()),
    ]
  }

  fn sections(&self, cx: &App) -> Vec<Section> {
    let restarts = if self.restarts > 0 {
      Tone::Warning
    } else {
      Tone::Neutral
    };
    let mut tiles = vec![
      ("Ready", self.ready.clone().into(), Tone::Neutral),
      ("Restarts", self.restarts.to_string().into(), restarts),
    ];
    if let Some((cpu, memory)) = usage(self, cx) {
      tiles.extend([
        ("CPU", format_cpu(cpu).into(), Tone::Neutral),
        ("Memory", bytesize::ByteSize(memory).to_string().into(), Tone::Neutral),
      ]);
    }
    let containers = self.containers.iter().map(|container| {
      let (state, tone) = if container.ready {
        ("Ready", Tone::Success)
      } else {
        ("Not ready", Tone::Danger)
      };
      let item = Item::new(AppIcon::Container, container.name.clone())
        .detail(container.image.clone())
        .badge(state, tone);
      match container.restart_count {
        0 => item,
        1 => item.badge("1 restart", Tone::Warning),
        count => item.badge(format!("{count} restarts"), Tone::Warning),
      }
    });
    vec![
      Section::Tiles("", tiles),
      Section::Items("Containers", containers.collect()),
      Section::Items("Volumes", claims(self)),
    ]
  }

  fn actions(&self) -> Vec<Action> {
    let object = ObjectRef::of(self);
    let open = |label: &'static str, icon: AppIcon, tab: DetailTab| {
      let object = object.clone();
      Action::new(label, icon, move |_, cx| services::open_object(&object, tab, cx))
    };
    let (name, namespace) = (self.name.clone(), self.namespace.clone());
    let mut actions = vec![
      open("View logs", AppIcon::Logs, DetailTab::Logs),
      open("Open terminal", AppIcon::Terminal, DetailTab::Terminal),
      Action::new("Restart", AppIcon::Restart, move |_, cx| {
        services::restart_pod(name.clone(), namespace.clone(), cx);
      })
      .prominent(),
      forward_action(&object),
    ];
    if !super::is_system(&object) {
      let (name, namespace) = (self.name.clone(), self.namespace.clone());
      actions.push(
        Action::new("Force delete…", AppIcon::Kill, move |window, cx| {
          Destructive::ForceDeletePod {
            name: name.clone(),
            namespace: namespace.clone(),
          }
          .request(window, cx);
        })
        .destructive(),
      );
    }
    actions
  }

  fn poll(cx: &mut App) {
    services::refresh_pod_metrics(cx);
  }

  fn pane(&self, tab: DetailTab, window: &mut Window, cx: &mut App) -> Option<Pane> {
    let object = ObjectRef::of(self);
    let sources: Vec<SharedString> = self.log_sources.iter().map(|name| name.clone().into()).collect();
    match tab {
      DetailTab::Logs => {
        let start = Rc::new(move |request: LogRequest, chunks, cx: &mut App| {
          let source = LogSource::Pod {
            name: object.name.clone(),
            container: request.source.map(|source| source.to_string()),
            previous: request.previous,
          };
          services::follow_logs(source, object.namespace.clone(), chunks, cx)
        });
        Some(LogsPane::open(sources, self.restarts > 0, start, window, cx))
      }
      DetailTab::Terminal => {
        let place = object.key();
        let running = self.phase == PodPhase::Running;
        let start: StartShell = Rc::new(move |container, cx| {
          if !running {
            return Err("The pod isn't running.".into());
          }
          Ok(TerminalSessionType::kubectl_exec(
            services::current_session(cx),
            object.name.clone(),
            object.namespace.clone(),
            container.map(SharedString::to_string),
            services::preferred_shell(cx),
          ))
        });
        Some(ShellPane::open(place, sources, start, cx))
      }
      DetailTab::Describe => Some(TextPane::open(
        "yaml",
        move |cx| services::describe_pod(&object, cx),
        window,
        cx,
      )),
      _ => None,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn cpu_reads_naturally_at_any_size() {
    assert_eq!(format_cpu(0.4), "0m");
    assert_eq!(format_cpu(250.), "250m");
    assert_eq!(format_cpu(1500.), "1.5 cores");
  }
}
