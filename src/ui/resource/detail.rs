use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, v_flex};
use gpui_kit::{App, Div, FontWeight, IntoElement, SharedString, div, prelude::*, rems};

pub fn section_title(title: impl Into<SharedString>) -> Div {
  div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title.into())
}

/// The scrolling body every text-like pane shares.
pub fn pane_scroll(id: &'static str, content: impl IntoElement) -> impl IntoElement {
  div()
    .id(id)
    .size_full()
    .overflow_y_scrollbar()
    .child(div().p_4().child(content))
}

/// Centred text for a pane or table with nothing to show.
pub fn message(icon: impl Into<Icon>, title: impl Into<SharedString>, body: impl Into<SharedString>, cx: &App) -> Div {
  v_flex()
    .size_full()
    .items_center()
    .justify_center()
    .gap_2()
    .p_8()
    .text_center()
    .child(icon.into().large().text_color(cx.theme().muted_foreground))
    .child(div().font_weight(FontWeight::SEMIBOLD).child(title.into()))
    .child(
      div()
        .max_w(rems(26.))
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(body.into()),
    )
}
