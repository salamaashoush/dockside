//! Prompt flows for volume Backup, Restore, and Clone actions wired from
//! the volume row menu.

use gpui_kit::{App, Window};

use crate::services;
use crate::ui::prompt::{Field, ask};

pub fn prompt_backup_volume(name: String, _window: &mut Window, cx: &mut App) {
  let opts = gpui_kit::PathPromptOptions {
    files: false,
    directories: true,
    multiple: false,
    prompt: Some("Choose Backup Folder".into()),
  };
  let rx = cx.prompt_for_paths(opts);
  cx.spawn(async move |cx| {
    if let Ok(Ok(Some(paths))) = rx.await
      && let Some(dir) = paths.into_iter().next()
    {
      cx.update(|cx| services::backup_volume(name, dir, cx));
    }
  })
  .detach();
}

pub fn prompt_restore_volume(name: String, _window: &mut Window, cx: &mut App) {
  let opts = gpui_kit::PathPromptOptions {
    files: true,
    directories: false,
    multiple: false,
    prompt: Some("Choose Backup Archive".into()),
  };
  let rx = cx.prompt_for_paths(opts);
  cx.spawn(async move |cx| {
    if let Ok(Ok(Some(paths))) = rx.await
      && let Some(path) = paths.into_iter().next()
    {
      cx.update(|cx| services::restore_volume(name, path, cx));
    }
  })
  .detach();
}

pub fn prompt_clone_volume(volume: String, window: &mut Window, cx: &mut App) {
  let name = Field::new("Name", &format!("{volume}-clone"), window, cx);
  let title = format!("Clone {volume}");
  let clone = move |mut values: Vec<String>, _: &mut Window, cx: &mut App| {
    services::clone_volume(volume.clone(), values.remove(0), cx);
  };
  ask(title, "Clone", vec![name], clone, window, cx);
}
