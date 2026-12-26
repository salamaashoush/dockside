//! Shared form primitives so every dialog uses one consistent field
//! layout: a small muted label above a full-width control, and section
//! headers between groups. Use these instead of bare placeholder-only
//! inputs.

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, Div, Entity, IntoElement, ParentElement, Styled, Window, div, prelude::FluentBuilder, px,
};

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

/// A [`form_field`] offering a few alternatives, all in view.
pub fn choice_field(
  label: &'static str,
  options: &[&'static str],
  selected: usize,
  hint: Option<&str>,
  cx: &App,
  on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
  let tabs = TabBar::new(label)
    .segmented()
    .small()
    .selected_index(selected)
    .children(options.iter().map(|option| Tab::new().label(*option)))
    .on_click(move |ix: &usize, window, cx| on_pick(*ix, window, cx));
  // The bar would otherwise stretch, with its options huddled at one end.
  form_field(label, h_flex().child(tabs), hint, cx)
}

/// Something that is on or off, with its label beside it.
pub fn switch_field(
  label: &'static str,
  checked: bool,
  hint: Option<&str>,
  cx: &App,
  on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Div {
  h_flex()
    .items_start()
    .gap_3()
    .child(
      Switch::new(label)
        .accessibility_label(label)
        .checked(checked)
        .on_click(move |checked, window, cx| on_change(*checked, window, cx)),
    )
    .child(v_flex().text_sm().child(label).children(hint.map(|hint| {
      div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(hint.to_string())
    })))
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

/// One line: what it is on the left, what to do about it on the right.
pub fn form_row(label: &'static str, hint: &'static str, control: AnyElement, cx: &App) -> Div {
  v_flex().px_3().py_2p5().gap_1().child(
    h_flex()
      .gap_6()
      .justify_between()
      .child(
        v_flex()
          .flex_1()
          .min_w_0()
          .child(div().text_sm().child(label))
          .when(!hint.is_empty(), |el| {
            el.child(div().text_xs().text_color(cx.theme().muted_foreground).child(hint))
          }),
      )
      .child(div().flex_shrink_0().child(control)),
  )
}

/// [`form_row`]s in a frame of their own.
pub fn form_rows(title: &'static str, rows: Vec<Div>, cx: &App) -> Div {
  let border = cx.theme().border;
  v_flex().gap_2().child(crate::ui::resource::section_title(title)).child(
    v_flex()
      .border_1()
      .border_color(border)
      .rounded(cx.theme().radius)
      .children(
        rows
          .into_iter()
          .enumerate()
          .map(|(ix, row)| row.when(ix > 0, |row| row.border_t_1().border_color(border))),
      ),
  )
}
