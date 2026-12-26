//! What every key does, read from the bindings themselves.

use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::{App, Context, Keystroke, Render, Window, div, prelude::*, rems};

use super::resource::section_title;
use super::shell::DialogShell;
use crate::keybindings::{Shortcut, shortcuts};

struct Sheet;

fn key_cap(key: Keystroke) -> Kbd {
  if key.modifiers.shift && key.key == "/" {
    return Kbd::label("?");
  }
  Kbd::new(key)
}

fn render_group(title: &'static str, shortcuts: &[Shortcut], cx: &App) -> gpui_kit::Div {
  let muted = cx.theme().muted_foreground;
  let mut rows: Vec<(&'static str, Vec<Keystroke>)> = Vec::new();
  for shortcut in shortcuts.iter().filter(|shortcut| shortcut.group == title) {
    let keys = shortcut.binding.keystrokes().iter().map(|key| Keystroke {
      modifiers: *key.modifiers(),
      key: key.key().into(),
      key_char: None,
    });
    match rows.iter_mut().find(|(what, _)| *what == shortcut.what) {
      Some((_, known)) => known.extend(keys),
      None => rows.push((shortcut.what, keys.collect())),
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
        .child(h_flex().gap_1().children(keys.into_iter().map(key_cap)))
    }))
}

impl Render for Sheet {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let shortcuts = shortcuts();
    let column = || v_flex().flex_1().min_w(rems(16.)).gap_5();
    h_flex()
      .items_start()
      .gap_8()
      .child(column().child(render_group("Go to", &shortcuts, cx)))
      .child(
        column()
          .child(render_group("Anywhere", &shortcuts, cx))
          .child(render_group("On what is selected", &shortcuts, cx)),
      )
  }
}

pub fn open(window: &mut Window, cx: &mut App) {
  let sheet = cx.new(|_| Sheet);
  DialogShell::new("Keyboard shortcuts")
    .width(680.)
    .show(sheet, window, cx);
}
