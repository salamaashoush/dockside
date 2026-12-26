//! Choosing the key of every shortcut.

use gpui_kit::component::{ActiveTheme, Sizable, button::Button, h_flex};
use gpui_kit::{Context, Div, Keystroke, div, prelude::*};

use super::SettingsView;
use crate::keybindings::{GROUPS, Shortcut, choose, rebind, shortcuts};
use crate::services;
use crate::state::settings_state;
use crate::ui::components::{form_row, form_rows};
use crate::ui::shortcuts::key_cap;

impl SettingsView {
  pub(super) fn render_keys(&self, cx: &Context<'_, Self>) -> Vec<Div> {
    let shortcuts = shortcuts();
    let groups = GROUPS.iter().map(|group| {
      // A second key for the same thing stays as it is.
      let mut seen = Vec::new();
      let rows = shortcuts.iter().filter(|shortcut| {
        let is_first = !seen.contains(&shortcut.what);
        seen.push(shortcut.what);
        shortcut.group == *group && is_first
      });
      let rows = rows.map(|shortcut| self.render_key(shortcut, cx)).collect();
      form_rows(group, rows, cx)
    });
    groups.collect()
  }

  fn render_key(&self, shortcut: &Shortcut, cx: &Context<'_, Self>) -> Div {
    let what = shortcut.what;
    let chosen = &settings_state(cx).read(cx).settings.shortcuts;
    let is_changed = chosen.contains_key(what);
    let is_recording = self.recording.as_ref().is_some_and(|(recorded, _)| *recorded == what);
    let muted = cx.theme().muted_foreground;
    let control = if is_recording {
      h_flex()
        .gap_3()
        .child(div().text_sm().text_color(muted).child("Press the new key"))
        .child(
          Button::new("cancel-recording")
            .label("Cancel")
            .outline()
            .small()
            .on_click(cx.listener(|this, _, _, cx| {
              this.recording = None;
              cx.notify();
            })),
        )
    } else {
      h_flex()
        .gap_3()
        .children(key_cap(shortcut.key(chosen), cx))
        .when(is_changed, |el| {
          el.child(
            Button::new(gpui_kit::SharedString::from(format!("default-{what}")))
              .label("Use default")
              .outline()
              .small()
              .on_click(cx.listener(move |this, _, _, cx| {
                this.errors.remove(what);
                save(what, None, cx);
                cx.notify();
              })),
          )
        })
        .child(
          Button::new(gpui_kit::SharedString::from(format!("change-{what}")))
            .label("Change")
            .accessibility_label(format!("Change the key for {what}"))
            .outline()
            .small()
            .on_click(cx.listener(move |this, _, _, cx| this.record(what, cx))),
        )
    };
    form_row(what, "", control.into_any_element(), cx).when_some(self.errors.get(what), |el, why| {
      el.child(div().text_sm().text_color(cx.theme().danger).child(why.clone()))
    })
  }

  fn record(&mut self, what: &'static str, cx: &mut Context<'_, Self>) {
    self.errors.remove(what);
    let view = cx.entity().downgrade();
    // Before anything else reacts to it, since it may be a shortcut already.
    let pressed = cx.intercept_keystrokes(move |event, _, cx| {
      cx.stop_propagation();
      let (view, key) = (view.clone(), event.keystroke.clone());
      cx.defer(move |cx| {
        let _ = view.update(cx, |this, cx| this.on_key(what, &key, cx));
      });
    });
    self.recording = Some((what, pressed));
    cx.notify();
  }

  fn on_key(&mut self, what: &'static str, key: &Keystroke, cx: &mut Context<'_, Self>) {
    self.recording = None;
    if key.key != "escape" {
      let chosen = settings_state(cx).read(cx).settings.shortcuts.clone();
      match choose(what, key, &chosen, cx) {
        Ok(key) => save(what, Some(key), cx),
        Err(why) => {
          self.errors.insert(what, why);
        }
      }
    }
    cx.notify();
  }
}

fn save(what: &'static str, key: Option<String>, cx: &mut gpui_kit::App) {
  let before = settings_state(cx).read(cx).settings.shortcuts.clone();
  services::change_settings(cx, |settings| match key {
    Some(key) => {
      settings.shortcuts.insert(what.to_string(), key);
    }
    None => {
      settings.shortcuts.remove(what);
    }
  });
  rebind(&before, cx);
}
