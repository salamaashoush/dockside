//! What Dockside is doing right now, along the bottom of the window.

use gpui_kit::component::{ActiveTheme, Sizable, h_flex, progress::Progress, v_flex};
use gpui_kit::{App, IntoElement, div, prelude::*, px, rems};

use super::components::spinning_loader;
use crate::services::task_manager;

pub fn render(cx: &App) -> Option<impl IntoElement + use<>> {
  /// More would push the page away.
  const SHOWN: usize = 3;
  let tasks = task_manager(cx);
  let tasks = tasks.read(cx).running();
  if tasks.len() == 0 {
    return None;
  }
  let theme = cx.theme();
  let hidden = tasks.len().saturating_sub(SHOWN);
  let rows = tasks.take(SHOWN).map(|task| {
    h_flex()
      .gap_3()
      .text_sm()
      .child(spinning_loader(px(14.), theme.primary))
      .child(
        div()
          .flex_shrink_0()
          .child(task.description.trim_end_matches("...").to_string()),
      )
      .child(
        div()
          .flex_1()
          .min_w_0()
          .truncate()
          .text_color(theme.muted_foreground)
          .children(task.status.clone()),
      )
      .when_some(task.progress, |el, progress| {
        el.child(
          Progress::new(task.description.clone())
            .w(rems(10.))
            .xsmall()
            .value(progress * 100.),
        )
        .child(
          div()
            .w(rems(2.5))
            .text_right()
            .text_color(theme.muted_foreground)
            .child(format!("{:.0}%", progress * 100.)),
        )
      })
  });
  Some(
    v_flex()
      .w_full()
      .flex_shrink_0()
      .gap_1()
      .py_2()
      .px_4()
      .bg(theme.sidebar)
      .border_t_1()
      .border_color(theme.border)
      .children(rows)
      .when(hidden > 0, |el| {
        el.child(
          div()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(format!("and {hidden} more")),
        )
      }),
  )
}
