//! Settings as a file: to keep, to move to another computer, to start over.

use gpui_kit::component::{Sizable, button::Button, h_flex};
use gpui_kit::{Context, Div, PathPromptOptions, prelude::*};

use super::SettingsView;
use crate::services;
use crate::state::{AppSettings, settings_state};
use crate::ui::components::{form_row, form_rows};
use crate::ui::destructive::{Prompt, confirm};

const NAME: &str = "dockside-settings.json";

fn export(cx: &mut gpui_kit::App) {
  let folder = dirs::home_dir().unwrap_or_default();
  let chosen = cx.prompt_for_new_path(&folder, Some(NAME));
  cx.spawn(async move |cx| {
    let Ok(Ok(Some(path))) = chosen.await else {
      return;
    };
    cx.update(|cx| {
      let saved = settings_state(cx).read(cx).settings.write_file(&path);
      match saved {
        Ok(()) => services::report_success(format!("Saved settings to {}", path.display()), cx),
        Err(err) => services::report_failure(format!("Couldn't save settings: {err:#}"), cx),
      }
    });
  })
  .detach();
}

impl SettingsView {
  fn import(window: &mut gpui_kit::Window, cx: &mut Context<'_, Self>) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
      files: true,
      directories: false,
      multiple: false,
      prompt: Some("Import".into()),
    });
    cx.spawn_in(window, async move |this, cx| {
      let Ok(Ok(Some(paths))) = chosen.await else {
        return;
      };
      let Some(path) = paths.first() else {
        return;
      };
      let read = AppSettings::read_file(path);
      let _ = this.update_in(cx, |this, window, cx| match read {
        Ok(settings) => {
          this.replace(settings, window, cx);
          services::report_success("Imported settings".into(), cx);
        }
        Err(err) => services::report_failure(format!("These aren't Dockside's settings: {err:#}"), cx),
      });
    })
    .detach();
  }
}

pub fn render(cx: &Context<'_, SettingsView>) -> Div {
  let view = cx.entity();
  let button = |id: &'static str, label: &'static str| Button::new(id).label(label).outline().small();
  let show = button("show-settings", "Show file").on_click(|_, _, cx| cx.reveal_path(&AppSettings::config_path()));
  let export = button("export-settings", "Export…").on_click(|_, _, cx| export(cx));
  let import = button("import-settings", "Import…").on_click(cx.listener(|_, _, window, cx| {
    SettingsView::import(window, cx);
  }));
  let reset = button("reset-settings", "Reset…").on_click(move |_, window, cx| {
    let view = view.clone();
    let prompt = Prompt {
      title: "Reset all settings?".into(),
      consequence: "Pins, SSH hosts, the chosen cluster and local DNS stay as they are.".into(),
      action: "Reset",
    };
    confirm(prompt, window, cx, move |window, cx| {
      view.update(cx, |this, cx| {
        let settings = settings_state(cx).read(cx).settings.reset();
        this.replace(settings, window, cx);
      });
    });
  });
  let rows = vec![
    form_row(
      "Settings file",
      "Includes pins and the addresses of SSH hosts, but no passwords.",
      h_flex()
        .gap_2()
        .child(show)
        .child(import)
        .child(export)
        .into_any_element(),
      cx,
    ),
    form_row(
      "Start over",
      "Every setting as it was at first.",
      reset.into_any_element(),
      cx,
    ),
  ];
  form_rows("File", rows, cx)
}
