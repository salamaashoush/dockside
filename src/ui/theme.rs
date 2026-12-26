//! Applies themes, making up for what a theme file gets wrong.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::theme::{ActiveTheme, Colorize, Theme, ThemeConfig};
use gpui_kit::{Anchor, App, Hsla, Rgba, SharedString, px};

/// WCAG's minimum for text this size. Most bundled themes give secondary text
/// less, some barely half of it.
const MIN_CONTRAST: f32 = 4.5;

/// Correct every theme from here on, including the ones the registry applies
/// by itself when a theme file changes.
pub fn init(cx: &mut App) {
  // The top right corner holds every page's toolbar buttons.
  Theme::update(cx, |theme| theme.notification.placement = Anchor::BottomRight);
  cx.observe_global::<Theme>(correct).detach();
}

/// Switch to `config` and refresh every window.
pub fn apply(config: &Rc<ThemeConfig>, cx: &mut App) {
  Theme::update(cx, |theme| theme.apply_config(config));
  correct(cx);
}

/// Everything is sized relative to this.
pub fn set_text_size(size: f32, cx: &mut App) {
  Theme::update(cx, |theme| theme.font_size = px(size));
}

fn correct(cx: &mut App) {
  let theme = cx.theme();
  let page = Some(theme.background);
  // Editors fill their pane, so another shade shows as a stripe beside it.
  let editor = &theme.highlight_theme.style;
  if (editor.editor_background, editor.editor_gutter_background) != (page, page) {
    Theme::update(cx, |theme| {
      let editor = &mut Arc::make_mut(&mut theme.highlight_theme).style;
      editor.editor_background = page;
      editor.editor_gutter_background = page;
    });
  }
  let theme = cx.theme();
  // Highlights are often translucent, so judge them over what they cover.
  let highlighted = theme.background.blend(theme.list_active);
  let surfaces = [theme.background, theme.sidebar, theme.popover, highlighted];
  let muted = readable(theme.muted_foreground, theme.foreground, &surfaces);
  let table_head = readable(
    theme.table_head_foreground,
    theme.foreground,
    &[theme.background.blend(theme.table_head)],
  );
  let tab = readable(
    theme.tab_foreground,
    theme.foreground,
    &[
      theme.background.blend(theme.tab_bar),
      theme.background.blend(theme.tab_bar_segmented),
    ],
  );
  let current = (
    theme.muted_foreground,
    theme.table_head_foreground,
    theme.tab_foreground,
  );
  if (muted, table_head, tab) != current {
    Theme::update(cx, |theme| {
      theme.muted_foreground = muted;
      theme.table_head_foreground = table_head;
      theme.tab_foreground = tab;
    });
  }
}

/// The user's terminal font if it is installed, else the platform's.
///
/// A missing font is silently replaced by a proportional one, which a
/// character grid renders as widely spaced letters.
pub fn terminal_font(preferred: &str, cx: &App) -> SharedString {
  let preferred = preferred.trim();
  if !preferred.is_empty() && cx.text_system().all_font_names().iter().any(|name| name == preferred) {
    return preferred.to_string().into();
  }
  cx.theme().mono_font_family.clone()
}

/// Move `text` towards `strongest` until it can be read on every surface.
pub fn readable(text: Hsla, strongest: Hsla, surfaces: &[Hsla]) -> Hsla {
  let worst = |color: Hsla| {
    surfaces
      .iter()
      .map(|surface| contrast(color, *surface))
      .fold(f32::INFINITY, f32::min)
  };
  if worst(text) >= MIN_CONTRAST {
    return text;
  }
  // The factor is the share of the colour it is called on.
  (1..=10u8)
    .map(|step| strongest.mix_oklab(text, f32::from(step) / 10.))
    .find(|color| worst(*color) >= MIN_CONTRAST)
    .unwrap_or(strongest)
}

fn contrast(a: Hsla, b: Hsla) -> f32 {
  let (a, b) = (luminance(a), luminance(b));
  (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn luminance(color: Hsla) -> f32 {
  let Rgba { r, g, b, .. } = color.into();
  let linear = |channel: f32| {
    if channel <= 0.039_28 {
      channel / 12.92
    } else {
      ((channel + 0.055) / 1.055).powf(2.4)
    }
  };
  0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

#[cfg(test)]
mod tests {
  use gpui_kit::TestAppContext;
  use gpui_kit::component::theme::ThemeSet;

  use super::*;

  #[gpui_kit::test]
  fn secondary_text_is_readable_in_every_bundled_theme(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let mut checked = 0;
    let mut still_secondary = 0;
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/themes")).unwrap() {
      let set: ThemeSet = serde_json::from_str(&std::fs::read_to_string(entry.unwrap().path()).unwrap()).unwrap();
      for config in set.themes {
        let name = config.name.clone();
        cx.update(|cx| {
          apply(&Rc::new(config), cx);
          let theme = cx.theme();
          for surface in [theme.background, theme.sidebar] {
            // A theme whose main text is hard to read can't be saved here.
            let best = contrast(theme.foreground, surface).min(MIN_CONTRAST);
            let actual = contrast(theme.muted_foreground, surface);
            assert!(
              actual >= best - 0.01,
              "{name}: {actual:.2} on a surface that allows {best:.2}"
            );
          }
          if theme.muted_foreground != theme.foreground {
            still_secondary += 1;
          }
        });
        checked += 1;
      }
    }
    assert!(checked > 30, "only {checked} themes found");
    assert!(
      still_secondary * 10 >= checked * 9,
      "secondary text matches the main text in {} themes",
      checked - still_secondary
    );
  }

  #[gpui_kit::test]
  fn themes_applied_by_the_registry_are_corrected_too(cx: &mut TestAppContext) {
    cx.update(|cx| {
      gpui_kit::init(cx);
      init(cx);
    });
    let source = include_str!("../../themes/tokyonight.json");
    let set: ThemeSet = serde_json::from_str(source).unwrap();
    let config = Rc::new(set.themes.into_iter().next().unwrap());
    cx.update(|cx| Theme::update(cx, |theme| theme.apply_config(&config)));
    cx.run_until_parked();
    cx.update(|cx| {
      let theme = cx.theme();
      assert!(contrast(theme.muted_foreground, theme.background) >= MIN_CONTRAST);
    });
  }
}
