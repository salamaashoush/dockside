//! The single header bar shared by every Kubernetes view so the whole
//! k8s surface reads as one app instead of separate bolted-on screens.
//!
//! Layout: `[ left (tabs or title) ............ actions  namespace  context ]`
//! The context selector is always rightmost (the "which cluster am I on"
//! anchor, like Lens' cluster badge) and present on every k8s view.

use gpui_kit::component::{h_flex, theme::ActiveTheme, v_flex};
use gpui_kit::{App, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px};

use super::{HEADER_HEIGHT, PAGE_INSET, render_context_selector, render_namespace_selector};
use crate::state::docker_state;

/// Build the shared k8s header bar.
///
/// - `left`: the tab bar (group views) or a title block (Overview / Clusters).
/// - `show_namespace`: include the namespace selector (false for the
///   Clusters manager, which is not namespace-scoped).
/// - `actions`: optional right-aligned buttons (refresh, add…). Pass an
///   empty `div()` when there are none.
pub fn render_k8s_header(
  left: impl IntoElement,
  show_namespace: bool,
  actions: impl IntoElement,
  cx: &App,
) -> impl IntoElement {
  let colors = cx.theme().colors;
  let state = docker_state(cx).read(cx);
  // Connection health, visible on every k8s view: green = reachable,
  // red = last call errored, grey = not loaded yet.
  let status = if state.k8s_error.is_some() {
    colors.danger
  } else if state.k8s_available {
    colors.success
  } else {
    colors.muted_foreground
  };
  let context = h_flex()
    .gap_2()
    .child(actions)
    .when(show_namespace, |el| el.child(render_namespace_selector(cx)))
    .child(div().size(px(8.)).rounded_full().bg(status).flex_shrink_0())
    .child(render_context_selector(cx));
  render_page_header(left, context, cx)
}

/// The top of every page: its title or tabs, and on the right what they
/// belong to, such as a cluster or an engine.
pub fn render_page_header(left: impl IntoElement, context: impl IntoElement, cx: &App) -> impl IntoElement {
  let colors = cx.theme().colors;
  h_flex()
    .w_full()
    .h(px(HEADER_HEIGHT))
    .flex_shrink_0()
    .bg(colors.tab_bar)
    .child(v_flex().flex_1().min_w_0().h_full().justify_end().child(left))
    .child(
      // Tabs draw their own baseline, so each half draws its part of the edge.
      h_flex()
        .h_full()
        .border_b_1()
        .border_color(colors.border)
        .px(px(PAGE_INSET))
        .flex_shrink_0()
        .child(context),
    )
}

/// The title of a page without tabs, placed where a tab bar would be.
pub fn header_title(title: impl Into<String>, subtitle: impl Into<String>, cx: &App) -> impl IntoElement {
  let colors = cx.theme().colors;
  let title = title.into();
  let subtitle = subtitle.into();
  v_flex()
    .size_full()
    .justify_center()
    .border_b_1()
    .border_color(colors.border)
    .px(px(PAGE_INSET))
    .child(
      div()
        .text_sm()
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(colors.foreground)
        .child(title),
    )
    .when(!subtitle.is_empty(), |el| {
      el.child(div().text_xs().text_color(colors.muted_foreground).child(subtitle))
    })
}
