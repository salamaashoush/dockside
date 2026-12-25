use std::collections::HashMap;

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::{App, Div, FontWeight, IntoElement, SharedString, div, prelude::*, rems};

use crate::ui::components::Tone;

/// A labelled value in the detail pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
  pub label: &'static str,
  pub value: SharedString,
}

impl Fact {
  pub fn new(label: &'static str, value: impl Into<SharedString>) -> Self {
    Self {
      label,
      value: value.into(),
    }
  }

  /// Shows a dash when there is no value, so the row keeps its place.
  pub fn optional(label: &'static str, value: Option<impl Into<SharedString>>) -> Self {
    Self {
      label,
      value: value
        .map(Into::into)
        .filter(|value: &SharedString| !value.is_empty())
        .unwrap_or_else(|| "–".into()),
    }
  }
}

/// A block of the Info tab.
#[derive(Debug, Clone, PartialEq)]
pub enum Section {
  Facts(Vec<Fact>),
  /// Numbers worth seeing at a glance.
  Counts(&'static str, Vec<(&'static str, i64, Tone)>),
  /// Values people copy: images, keys, hosts.
  List(&'static str, Vec<SharedString>),
}

impl Section {
  pub fn labels(labels: &HashMap<String, String>) -> Self {
    Self::pairs("Labels", labels)
  }

  /// Keys and values in a stable order.
  pub fn pairs(title: &'static str, pairs: &HashMap<String, String>) -> Self {
    let mut lines: Vec<SharedString> = pairs.iter().map(|(k, v)| format!("{k}={v}").into()).collect();
    lines.sort();
    Self::List(title, lines)
  }

  fn is_empty(&self) -> bool {
    match self {
      Self::Facts(facts) => facts.is_empty(),
      Self::Counts(_, counts) => counts.is_empty(),
      Self::List(_, lines) => lines.is_empty(),
    }
  }

  fn render(self, cx: &App) -> Div {
    let theme = cx.theme();
    match self {
      Self::Facts(facts) => v_flex().gap_2().text_sm().children(facts.into_iter().map(|fact| {
        h_flex()
          .items_start()
          .gap_4()
          .child(
            div()
              .w(rems(8.))
              .flex_shrink_0()
              .text_color(theme.muted_foreground)
              .child(fact.label),
          )
          .child(div().flex_1().min_w_0().whitespace_normal().child(fact.value))
      })),
      Self::Counts(title, counts) => v_flex()
        .gap_2()
        .child(section_title(title))
        .child(
          h_flex()
            .gap_6()
            .children(counts.into_iter().map(|(label, value, tone)| {
              v_flex()
                .child(
                  div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(tone != Tone::Neutral, |el| el.text_color(tone.color(cx)))
                    .child(value.to_string()),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(label))
            })),
        ),
      Self::List(title, lines) => v_flex().gap_2().child(section_title(title)).child(
        v_flex()
          .gap_1()
          .text_xs()
          .font_family(theme.mono_font_family.clone())
          .text_color(theme.muted_foreground)
          .children(lines.into_iter().map(|line| div().whitespace_normal().child(line))),
      ),
    }
  }
}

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

pub(super) fn render_sections(sections: Vec<Section>, cx: &App) -> impl IntoElement + use<> {
  pane_scroll(
    "info",
    v_flex().gap_6().children(
      sections
        .into_iter()
        .filter(|section| !section.is_empty())
        .map(|section| section.render(cx)),
    ),
  )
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
