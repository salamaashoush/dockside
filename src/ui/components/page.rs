//! Page-level building blocks shared by every view, so headers, rows,
//! status pills, section labels, setting rows and empty states look the
//! same everywhere. Views compose these instead of hand-rolling layout.

use gpui_kit::component::{
  Icon,
  button::{Button, ButtonVariants},
  h_flex,
  theme::ActiveTheme,
  v_flex,
};
use gpui_kit::{
  AnyElement, App, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce,
  SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

/// Height of every page header. List rows, search bars and detail panes
/// align to the same 16px horizontal inset.
pub const HEADER_HEIGHT: f32 = 52.;
pub const PAGE_INSET: f32 = 16.;

/// Semantic colour role for status pills, icon tiles and dots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
  Success,
  Warning,
  Danger,
  Info,
  #[default]
  Neutral,
}

impl Tone {
  pub fn color(self, cx: &App) -> Hsla {
    let colors = &cx.theme().colors;
    match self {
      Self::Success => colors.success,
      Self::Warning => colors.warning,
      Self::Danger => colors.danger,
      Self::Info => colors.info,
      Self::Neutral => colors.muted_foreground,
    }
  }
}

/// Top bar of a page: title, optional subtitle and right-aligned actions.
#[derive(IntoElement)]
pub struct PageHeader {
  title: SharedString,
  subtitle: Option<SharedString>,
  actions: Vec<AnyElement>,
}

impl PageHeader {
  pub fn new(title: impl Into<SharedString>) -> Self {
    Self {
      title: title.into(),
      subtitle: None,
      actions: Vec::new(),
    }
  }

  #[must_use]
  pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
    self.subtitle = Some(subtitle.into());
    self
  }

  #[must_use]
  pub fn action(mut self, el: impl IntoElement) -> Self {
    self.actions.push(el.into_any_element());
    self
  }
}

impl RenderOnce for PageHeader {
  fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
    let colors = cx.theme().colors;
    h_flex()
      .h(px(HEADER_HEIGHT))
      .w_full()
      .flex_shrink_0()
      .px(px(PAGE_INSET))
      .gap(px(12.))
      .items_center()
      .justify_between()
      .border_b_1()
      .border_color(colors.border)
      .child(
        h_flex().min_w_0().gap(px(8.)).items_center().child(
          v_flex()
            .min_w_0()
            .child(
              div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.foreground)
                .truncate()
                .child(self.title),
            )
            .when_some(self.subtitle, |el, sub| {
              el.child(
                div()
                  .text_xs()
                  .text_color(colors.muted_foreground)
                  .truncate()
                  .child(sub),
              )
            }),
        ),
      )
      .child(
        h_flex()
          .flex_shrink_0()
          .gap(px(4.))
          .items_center()
          .children(self.actions),
      )
  }
}

/// Icon-only header/toolbar button with a tooltip. `active` renders it
/// filled, for toggles such as search.
pub fn toolbar_button(id: impl Into<ElementId>, icon: impl Into<Icon>, tooltip: &'static str, active: bool) -> Button {
  Button::new(id)
    .icon(icon)
    .compact()
    .tooltip(tooltip)
    .when(active, ButtonVariants::primary)
    .when(!active, ButtonVariants::ghost)
}

/// Small coloured dot used for at-a-glance state.
pub fn status_dot(tone: Tone, cx: &App) -> gpui_kit::Div {
  div().size(px(8.)).flex_shrink_0().rounded_full().bg(tone.color(cx))
}

/// Neutral outlined chip for metadata such as ports, drivers or tags.
pub fn meta_chip(label: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
  let colors = cx.theme().colors;
  div()
    .flex_shrink_0()
    .px(px(6.))
    .py(px(1.))
    .rounded(px(4.))
    .border_1()
    .border_color(colors.border)
    .text_xs()
    .text_color(colors.muted_foreground)
    .child(label.into())
}

/// One settings line: label and description on the left, control on the
/// right. Used by Settings and every toggle list (Prune, feature flags).
pub fn setting_row(
  label: impl Into<SharedString>,
  description: Option<&str>,
  control: impl IntoElement,
  cx: &App,
) -> gpui_kit::Div {
  let colors = cx.theme().colors;
  let description = description.map(ToString::to_string);
  h_flex()
    .w_full()
    .py(px(10.))
    .gap(px(24.))
    .items_center()
    .justify_between()
    .child(
      v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .child(
          div()
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(colors.foreground)
            .child(label.into()),
        )
        .when_some(description, |el, d| {
          el.child(div().text_xs().text_color(colors.muted_foreground).child(d))
        }),
    )
    .child(div().flex_shrink_0().child(control))
}

/// Bordered card that groups related setting rows, separated by hairlines.
pub fn setting_group(title: impl Into<SharedString>, rows: Vec<AnyElement>, cx: &App) -> gpui_kit::Div {
  let colors = cx.theme().colors;
  let last = rows.len().saturating_sub(1);
  v_flex()
    .w_full()
    .gap(px(8.))
    .child(
      div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(colors.muted_foreground)
        .child(title.into()),
    )
    .child(
      v_flex()
        .w_full()
        .px(px(16.))
        .rounded(px(10.))
        .border_1()
        .border_color(colors.border)
        .bg(colors.sidebar.opacity(0.5))
        .children(rows.into_iter().enumerate().map(|(i, row)| {
          div()
            .w_full()
            .when(i < last, |el| el.border_b_1().border_color(colors.border))
            .child(row)
        })),
    )
}

/// Centered empty state: icon, title, description and optional actions.
pub fn empty_state(
  icon: impl Into<Icon>,
  title: impl Into<SharedString>,
  description: impl Into<SharedString>,
  actions: Vec<AnyElement>,
  cx: &App,
) -> gpui_kit::Div {
  let colors = cx.theme().colors;
  v_flex()
    .size_full()
    .items_center()
    .justify_center()
    .gap(px(12.))
    .p(px(32.))
    .child(
      div()
        .size(px(56.))
        .rounded(px(14.))
        .bg(colors.sidebar)
        .border_1()
        .border_color(colors.border)
        .flex()
        .items_center()
        .justify_center()
        .child(icon.into().size(px(24.)).text_color(colors.muted_foreground)),
    )
    .child(
      div()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(colors.foreground)
        .child(title.into()),
    )
    .child(
      div()
        .max_w(px(420.))
        .text_sm()
        .text_center()
        .text_color(colors.muted_foreground)
        .child(description.into()),
    )
    .when(!actions.is_empty(), |el| {
      el.child(h_flex().pt(px(4.)).gap(px(8.)).children(actions))
    })
}

/// Clickable chip that opens a URL, used for published ports.
pub fn link_chip(
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  url: String,
  cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
  let colors = cx.theme().colors;
  div()
    .id(id)
    .flex_shrink_0()
    .px(px(6.))
    .py(px(1.))
    .rounded(px(4.))
    .border_1()
    .border_color(colors.primary.opacity(0.4))
    .text_xs()
    .text_color(colors.primary)
    .cursor_pointer()
    .hover(|s| s.bg(colors.primary.opacity(0.12)))
    .on_click(move |_, _, cx| {
      cx.stop_propagation();
      cx.open_url(&url);
    })
    .child(label.into())
}
