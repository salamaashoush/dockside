//! What every key does.

use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::{App, Context, Render, Window, div, prelude::*, rems};

use super::resource::section_title;
use super::shell::DialogShell;
use crate::keybindings::{GROUPS, keystroke, shortcuts};
use crate::state::settings_state;

struct Sheet;

/// The key as it is written on the keyboard.
pub fn key_cap(key: &str, cx: &App) -> Option<Kbd> {
  // The key that types a question mark.
  if key == "shift-/" {
    return Some(Kbd::label("?"));
  }
  Some(Kbd::new(keystroke(key, cx)?))
}

fn render_group(title: &'static str, cx: &App) -> gpui_kit::Div {
  let muted = cx.theme().muted_foreground;
  let chosen = &settings_state(cx).read(cx).settings.shortcuts;
  let mut rows: Vec<(&'static str, Vec<Kbd>)> = Vec::new();
  for shortcut in shortcuts().iter().filter(|shortcut| shortcut.group == title) {
    let key = key_cap(shortcut.key(chosen), cx);
    match rows.iter_mut().find(|(what, _)| *what == shortcut.what) {
      Some((_, known)) => known.extend(key),
      None => rows.push((shortcut.what, key.into_iter().collect())),
    }
  }
  v_flex()
    .gap_2()
    .child(section_title(title))
    .children(rows.into_iter().map(|(what, keys)| {
      h_flex()
        .justify_between()
        .gap_4()
        .text_sm()
        .child(div().text_color(muted).child(what))
        .child(h_flex().gap_1().children(keys))
    }))
}

impl Render for Sheet {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let [go_to, anywhere, selected] = GROUPS;
    let column = || v_flex().flex_1().min_w(rems(16.)).gap_5();
    h_flex()
      .items_start()
      .gap_8()
      .child(column().child(render_group(go_to, cx)))
      .child(
        column()
          .child(render_group(anywhere, cx))
          .child(render_group(selected, cx)),
      )
  }
}

pub fn open(window: &mut Window, cx: &mut App) {
  let sheet = cx.new(|_| Sheet);
  DialogShell::new("Keyboard shortcuts")
    .width(680.)
    .show(sheet, window, cx);
}
