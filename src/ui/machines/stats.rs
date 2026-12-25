use dockside_core::colima::{MachineId, MachineUsage};
use dockside_core::docker::format_bytes;
use gpui_kit::component::{ActiveTheme, Icon};
use gpui_kit::{App, Context, IntoElement, Render, Subscription, Task, Window, div, prelude::*};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{StateChanged, docker_state};
use crate::ui::components::render_loading;
use crate::ui::resource::{History, Pane, message, pane_scroll, stat_card, stat_cards};

/// What a machine is using, for as long as it runs.
pub(super) struct StatsPane {
  machine: MachineId,
  latest: Option<Result<MachineUsage, String>>,
  cpu: History,
  memory: History,
  disks: Vec<History>,
  /// `None` while the machine is stopped.
  sampling: Option<Task<()>>,
  _state: Subscription,
}

impl StatsPane {
  pub fn open(machine: MachineId, cx: &mut App) -> Pane {
    Pane::new(cx.new(|cx| {
      let mut pane = Self {
        machine,
        latest: None,
        cpu: History::out_of(100.),
        memory: History::out_of(100.),
        disks: Vec::new(),
        sampling: None,
        _state: cx.subscribe(&docker_state(cx), |this: &mut Self, _, event, cx| {
          if matches!(event, StateChanged::MachinesUpdated) {
            this.follow_machine(cx);
          }
        }),
      };
      pane.follow_machine(cx);
      pane
    }))
  }

  /// Start and stop measuring along with the machine.
  fn follow_machine(&mut self, cx: &mut Context<'_, Self>) {
    let is_running = docker_state(cx)
      .read(cx)
      .get_machine(&self.machine)
      .is_some_and(dockside_core::colima::Machine::is_running);
    if !is_running {
      self.sampling = None;
      self.latest = None;
    } else if self.sampling.is_none() {
      let mut samples = services::follow_machine_usage(&self.machine, cx);
      self.sampling = Some(cx.spawn(async move |this, cx| {
        while let Some(sample) = samples.recv().await {
          if this.update(cx, |this, cx| this.record(sample, cx)).is_err() {
            break;
          }
        }
      }));
    }
    cx.notify();
  }

  fn record(&mut self, sample: anyhow::Result<MachineUsage>, cx: &mut Context<'_, Self>) {
    if let Ok(usage) = &sample {
      if let Some(percent) = usage.cpu_percent {
        self.cpu.push(percent);
      }
      self.memory.push(percent(usage.memory_used, usage.memory_total));
      self.disks.resize_with(usage.disks.len(), || History::out_of(100.));
      for (history, disk) in self.disks.iter_mut().zip(&usage.disks) {
        history.push(percent(disk.used, disk.total));
      }
    }
    self.latest = Some(sample.map_err(|err| format!("{err:#}")));
    cx.notify();
  }
}

#[allow(clippy::cast_precision_loss, reason = "a percentage for display")]
fn percent(used: u64, total: u64) -> f64 {
  if total == 0 {
    return 0.;
  }
  used as f64 / total as f64 * 100.
}

fn share(used: u64, total: u64) -> String {
  format!("{:.0}% of {}", percent(used, total), format_bytes(total))
}

impl Render for StatsPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let icon = || Icon::new(AppIcon::Activity);
    if self.sampling.is_none() {
      return message(
        icon(),
        "Not running",
        "A machine only uses processor and memory while it runs.",
        cx,
      );
    }
    let usage = match &self.latest {
      None => return render_loading("stats", cx),
      Some(Err(problem)) => return message(icon(), "Couldn't measure", problem.clone(), cx),
      Some(Ok(usage)) => usage,
    };
    let color = cx.theme().primary;
    let [one, five, fifteen] = usage.load;
    let disks = usage.disks.iter().zip(&self.disks).map(|(disk, history)| {
      let title = if disk.mounted_on == "/" {
        "System disk"
      } else {
        "Container disk"
      };
      stat_card(
        title,
        format_bytes(disk.used),
        share(disk.used, disk.total),
        history,
        color,
        cx,
      )
    });
    div().size_full().child(pane_scroll(
      "machine-stats",
      stat_cards()
        .child(stat_card(
          "CPU",
          usage
            .cpu_percent
            .map_or_else(|| "Measuring…".to_string(), |percent| format!("{percent:.1}%")),
          format!("Load {one:.2}, {five:.2}, {fifteen:.2}"),
          &self.cpu,
          color,
          cx,
        ))
        .child(stat_card(
          "Memory",
          format_bytes(usage.memory_used),
          share(usage.memory_used, usage.memory_total),
          &self.memory,
          color,
          cx,
        ))
        .children(disks),
    ))
  }
}
