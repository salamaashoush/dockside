//! The processes of a container, a machine or this computer, kept up to date
//! while they are looked at.

use std::rc::Rc;
use std::time::Duration;

use dockside_core::docker::format_bytes;
use dockside_core::processes::Process;
use dockside_core::time::{format_span, from_unix};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, v_flex};
use gpui_kit::{
  App, ClipboardItem, Context, Entity, Render, SharedString, Subscription, Task, Window, div, prelude::*,
};

use super::{Action, Cell, ColumnSpec, Pane, RowTable, message, pane_toolbar};
use crate::assets::AppIcon;
use crate::services::{self, ProcessPlace};
use crate::ui::components::{Tone, render_loading};
use crate::ui::destructive::{Prompt, confirm};

const EVERY: Duration = Duration::from_secs(2);

const COLUMNS: &[ColumnSpec] = &[
  ColumnSpec::new("command", "Command", 260.),
  ColumnSpec::new("cpu", "CPU", 80.),
  ColumnSpec::new("memory", "Memory", 100.),
  ColumnSpec::new("user", "User", 100.),
  ColumnSpec::new("pid", "PID", 80.),
  ColumnSpec::new("age", "Running for", 120.),
];

pub struct ProcessPane {
  place: ProcessPlace,
  processes: Vec<Process>,
  /// Why there is nothing newer. `None` before the first answer.
  answer: Option<Result<(), SharedString>>,
  filter: Entity<InputState>,
  table: RowTable,
  /// Drawn since the last look, so someone is watching.
  is_visible: bool,
  _typed: Subscription,
  _watch: Task<()>,
}

impl ProcessPane {
  pub fn open(place: ProcessPlace, window: &mut Window, cx: &mut App) -> Pane {
    Pane::new(cx.new(|cx| Self::new(place, window, cx)))
  }

  fn new(place: ProcessPlace, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter processes"));
    let view = cx.weak_entity();
    let actions = move |pid: &SharedString, cx: &App| {
      let view = view.upgrade();
      view.map_or_else(Vec::new, |view| view.read(cx).actions(pid))
    };
    Self {
      place,
      processes: Vec::new(),
      answer: None,
      table: RowTable::new("Processes", COLUMNS, window, cx)
        .sorted_by("cpu", false, cx)
        .actions(Rc::new(actions), cx),
      is_visible: true,
      _typed: cx.subscribe(&filter, |this, _, event, cx| {
        if matches!(event, InputEvent::Change) {
          this.show(cx);
        }
      }),
      filter,
      _watch: cx.spawn(async move |this, cx| {
        loop {
          let asked = this.update(cx, |this, cx| {
            std::mem::take(&mut this.is_visible).then(|| services::list_processes(&this.place, cx))
          });
          match asked {
            Err(_) => return,
            Ok(None) => {}
            Ok(Some(asked)) => {
              let answer = asked.await;
              if this.update(cx, |this, cx| this.receive(answer, cx)).is_err() {
                return;
              }
            }
          }
          cx.background_executor().timer(EVERY).await;
        }
      }),
    }
  }

  fn receive(&mut self, answer: anyhow::Result<Vec<Process>>, cx: &mut Context<'_, Self>) {
    self.answer = Some(match answer {
      Ok(processes) => {
        self.processes = processes;
        Ok(())
      }
      Err(err) => Err(format!("{err:#}").into()),
    });
    self.show(cx);
  }

  fn show(&mut self, cx: &mut Context<'_, Self>) {
    let filter = self.filter.read(cx).value().to_lowercase();
    let shown = self.processes.iter().filter(|process| matches(process, &filter));
    let rows = shown.map(|process| (process.pid.to_string().into(), cells(process)));
    self.table.set_keyed_rows(rows.collect(), cx);
    cx.notify();
  }

  fn actions(&self, pid: &SharedString) -> Vec<Action> {
    let found = self.processes.iter().find(|process| *pid == process.pid.to_string());
    let Some(process) = found.cloned() else {
      return Vec::new();
    };
    let copy = |label: &'static str, text: String| {
      Action::new(label, AppIcon::Copy, move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
      })
    };
    let (asked, forced) = (self.place.clone(), self.place.clone());
    let victim = process.clone();
    vec![
      copy("Copy command", process.command.clone()),
      copy("Copy PID", process.pid.to_string()),
      Action::new("End", IconName::CircleX, move |_, cx| {
        services::end_process(&asked, &process, false, cx);
      }),
      Action::new("Force to end…", AppIcon::Trash, move |window, cx| {
        let prompt = Prompt {
          title: format!("Force “{}” to end?", victim.program()),
          consequence: "It ends immediately, without a chance to save its state.".into(),
          action: "Force to end",
        };
        let (place, victim) = (forced.clone(), victim.clone());
        confirm(prompt, window, cx, move |_, cx| {
          services::end_process(&place, &victim, true, cx);
        });
      })
      .destructive(),
    ]
  }
}

/// Every word of the filter must appear somewhere.
fn matches(process: &Process, filter: &str) -> bool {
  let text = format!("{} {} {}", process.command, process.user, process.pid).to_lowercase();
  filter.split_whitespace().all(|word| text.contains(word))
}

#[allow(
  clippy::cast_possible_truncation,
  reason = "only orders rows, and percentages are small"
)]
fn cells(process: &Process) -> Vec<Cell> {
  let unknown = || Cell::Ranked("".into(), -1);
  let cpu = process.cpu.map_or_else(unknown, |cpu| {
    let rank = (cpu * 10.).round() as i64;
    let label: SharedString = format!("{cpu:.1}%").into();
    match rank {
      800.. => Cell::RankedText(label, Tone::Danger, rank),
      300.. => Cell::RankedText(label, Tone::Warning, rank),
      _ => Cell::Ranked(label, rank),
    }
  });
  let memory = process.memory.map_or_else(unknown, |bytes| {
    Cell::Ranked(format_bytes(bytes).into(), bytes.cast_signed())
  });
  let age = process.age.map_or_else(unknown, |age| {
    let span = from_unix(0).zip(from_unix(age)).map(|(from, to)| format_span(from, to));
    Cell::Ranked(span.unwrap_or_default().into(), age)
  });
  vec![
    Cell::Code(process.command.clone().into()),
    cpu,
    memory,
    Cell::text(process.user.clone()),
    Cell::Ranked(process.pid.to_string().into(), i64::from(process.pid)),
    age,
  ]
}

impl Render for ProcessPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    self.is_visible = true;
    let shown = self.table.len(cx);
    let body = match &self.answer {
      None => render_loading("processes", cx).into_any_element(),
      Some(Err(why)) => message(IconName::CircleX, "Couldn't list the processes", why.clone(), cx).into_any_element(),
      Some(Ok(())) if shown == 0 && !self.processes.is_empty() => {
        message(AppIcon::Search, "No matches", "No process passes the filter.", cx).into_any_element()
      }
      Some(Ok(())) if shown == 0 => {
        message(AppIcon::Activity, "No processes", "Nothing runs here.", cx).into_any_element()
      }
      Some(Ok(())) => self.table.render().into_any_element(),
    };
    let memory: u64 = self.processes.iter().filter_map(|process| process.memory).sum();
    let summary = match self.processes.len() {
      0 => String::new(),
      1 => format!("1 process, {}", format_bytes(memory)),
      count => format!("{count} processes, {}", format_bytes(memory)),
    };
    v_flex()
      .size_full()
      .child(
        pane_toolbar(cx)
          .gap_3()
          .child(
            div().flex_1().min_w_0().child(
              Input::new(&self.filter)
                .small()
                .cleanable(true)
                .aria_label("Filter processes")
                .prefix(Icon::new(AppIcon::Search).small()),
            ),
          )
          .child(
            div()
              .flex_shrink_0()
              .text_xs()
              .text_color(cx.theme().muted_foreground)
              .child(summary),
          ),
      )
      .child(div().flex_1().min_h_0().child(body))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn filters_look_at_command_user_and_id() {
    let process = Process {
      pid: 42,
      user: "nobody".into(),
      command: "/usr/bin/Tail -f log".into(),
      ..Default::default()
    };
    for filter in ["", "tail", "nobody 42", "log tail"] {
      assert!(matches(&process, filter), "{filter}");
    }
    assert!(!matches(&process, "tail root"));
  }
}
