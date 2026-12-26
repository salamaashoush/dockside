use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::{App, Div, FontWeight, Hsla, div, prelude::*, rems};

use crate::ui::components::Sparkline;

const SAMPLES: usize = 60;

/// The latest samples of one measurement, oldest first.
#[derive(Debug, Clone, Default)]
pub struct History {
  samples: Vec<f64>,
  ceiling: Option<f64>,
}

impl History {
  /// Drawn against all there is, instead of the highest sample.
  pub fn out_of(ceiling: f64) -> Self {
    Self {
      samples: Vec::new(),
      ceiling: Some(ceiling),
    }
  }

  /// Samples collected elsewhere, against `ceiling` if there is one.
  pub fn of(samples: impl Iterator<Item = f64>, ceiling: Option<f64>) -> Self {
    Self {
      samples: samples.collect(),
      ceiling,
    }
  }

  pub fn push(&mut self, sample: f64) {
    self.samples.push(sample);
    let excess = self.samples.len().saturating_sub(SAMPLES);
    self.samples.drain(..excess);
  }
}

/// Lays out [`stat_card`]s in as many columns as fit.
pub fn stat_cards() -> Div {
  h_flex().flex_wrap().items_stretch().gap_3()
}

/// One measurement: what it is now, what that means, and how it got there.
pub fn stat_card(title: &'static str, value: String, detail: String, history: &History, color: Hsla, cx: &App) -> Div {
  let theme = cx.theme();
  let mut chart = Sparkline::new(history.samples.clone(), color);
  if let Some(ceiling) = history.ceiling {
    chart = chart.max(ceiling);
  }
  v_flex()
    .flex_1()
    .min_w(rems(14.))
    .p_3()
    .gap_1()
    .border_1()
    .border_color(theme.border)
    .rounded(theme.radius)
    .child(div().text_sm().text_color(theme.muted_foreground).child(title))
    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(value))
    .child(div().text_xs().text_color(theme.muted_foreground).child(detail))
    .child(div().h(rems(3.)).w_full().child(chart))
}
