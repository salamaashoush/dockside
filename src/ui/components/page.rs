//! Page-level building blocks shared by every view, so headers, rows,
//! status pills, section labels, setting rows and empty states look the
//! same everywhere. Views compose these instead of hand-rolling layout.

use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::{
  App, ElementId, Hsla, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px,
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
