//! Questions asked before acting on a container.

use gpui_kit::{App, PathPromptOptions, Window};

use crate::services::{self, FilePlace};
use crate::ui::prompt::{Field, ask};

fn non_empty(value: &str) -> Option<String> {
  (!value.is_empty()).then(|| value.to_string())
}

pub fn rename(id: String, name: &str, window: &mut Window, cx: &mut App) {
  let fields = vec![Field::new("Name", name, window, cx)];
  let submit = move |values: Vec<String>, _: &mut Window, cx: &mut App| {
    services::rename_container(id.clone(), values[0].clone(), cx);
  };
  ask(format!("Rename {name}"), "Rename", fields, submit, window, cx);
}

pub fn commit(id: String, name: &str, window: &mut Window, cx: &mut App) {
  let fields = vec![
    Field::new("Repository", name, window, cx).hint("The container's current files become a new image."),
    Field::new("Tag", "latest", window, cx),
    Field::new("Comment", "", window, cx),
    Field::new("Author", "", window, cx),
  ];
  let submit = move |values: Vec<String>, _: &mut Window, cx: &mut App| {
    let tag = non_empty(&values[1]).unwrap_or_else(|| "latest".into());
    services::commit_container(
      id.clone(),
      values[0].clone(),
      tag,
      non_empty(&values[2]),
      non_empty(&values[3]),
      cx,
    );
  };
  ask(
    format!("Save {name} as an image"),
    "Save image",
    fields,
    submit,
    window,
    cx,
  );
}

pub fn export(id: String, name: &str, _window: &mut Window, cx: &mut App) {
  let home = dirs::home_dir().unwrap_or_default();
  let path = cx.prompt_for_new_path(&home, Some(&format!("{name}.tar")));
  cx.spawn(async move |cx| {
    if let Ok(Ok(Some(path))) = path.await {
      cx.update(|cx| services::export_container(id, path.display().to_string(), cx));
    }
  })
  .detach();
}

pub fn prompt_upload_to_container(id: String, window: &mut Window, cx: &mut App) {
  let source = cx.prompt_for_paths(PathPromptOptions {
    files: true,
    directories: true,
    multiple: false,
    prompt: Some("Choose".into()),
  });
  window
    .spawn(cx, async move |cx| {
      let Ok(Ok(Some(paths))) = source.await else { return };
      let Some(source) = paths.into_iter().next() else { return };
      cx.update(|window, cx| {
        let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let fields = vec![Field::new("Folder in the container", "/tmp", window, cx).hint("It has to exist already.")];
        let submit = move |values: Vec<String>, _: &mut Window, cx: &mut App| {
          let place = FilePlace::Container(id.clone());
          services::upload_files(&place, vec![source.clone()], values[0].clone(), |_| {}, cx);
        };
        ask(
          format!("Copy {name} into the container"),
          "Copy",
          fields,
          submit,
          window,
          cx,
        );
      })
      .ok();
    })
    .detach();
}

pub fn prompt_download_from_container(id: String, window: &mut Window, cx: &mut App) {
  let fields = vec![Field::new("File or folder in the container", "", window, cx)];
  let submit = move |values: Vec<String>, _: &mut Window, cx: &mut App| {
    let id = id.clone();
    let source = values[0].clone();
    let target = cx.prompt_for_paths(PathPromptOptions {
      files: false,
      directories: true,
      multiple: false,
      prompt: Some("Copy here".into()),
    });
    cx.spawn(async move |cx| {
      if let Ok(Ok(Some(paths))) = target.await
        && let Some(target) = paths.into_iter().next()
      {
        cx.update(|cx| services::download_files(&FilePlace::Container(id), vec![source], target, cx));
      }
    })
    .detach();
  };
  ask(
    "Copy from the container",
    "Choose destination…",
    fields,
    submit,
    window,
    cx,
  );
}
