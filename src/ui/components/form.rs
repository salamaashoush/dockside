//! Shared form primitives so every dialog uses one consistent field
//! layout: a small muted label above a full-width control, and section
//! headers between groups. Use these instead of bare placeholder-only
//! inputs.

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::{App, Div, Entity, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px};

/// A labelled form field: `label` (xs, muted) stacked above `control`,
/// full width. Optional `hint` renders muted under the control.
pub fn form_field(label: impl Into<String>, control: impl IntoElement, hint: Option<&str>, cx: &App) -> Div {
  let colors = cx.theme().colors;
  let hint = hint.map(ToString::to_string);
  div()
    .w_full()
    .flex()
    .flex_col()
    .gap(px(4.))
    .child(
      div()
        .text_xs()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(colors.muted_foreground)
        .child(label.into()),
    )
    .child(control)
    .when_some(hint, |el, h| {
      el.child(div().text_xs().text_color(colors.muted_foreground).child(h))
    })
}

/// A [`form_field`] holding a line of text, whose label screen readers say
/// too.
pub fn text_field(label: &'static str, input: &Entity<InputState>, hint: Option<&str>, cx: &App) -> Div {
  form_field(label, Input::new(input).aria_label(label).w_full(), hint, cx)
}

/// A section heading used to group related fields within a dialog.
pub fn form_section(title: impl Into<String>, cx: &App) -> impl IntoElement {
  let colors = cx.theme().colors;
  div()
    .w_full()
    .pt(px(4.))
    .text_sm()
    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
    .text_color(colors.foreground)
    .child(title.into())
}
