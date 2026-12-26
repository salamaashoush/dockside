//! Opens the dialogs that more than one part of the app offers.

use std::sync::Arc;

use dockside_core::docker::ComposeProject;
use gpui_kit::{App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Task, Window, div, px};

use super::prompt::{Field, ask_optional};
use super::shell::DialogShell;
use crate::services;
use crate::terminal::{LogStream, TerminalView};

/// Prompt the user for a path then stream `docker save <image_ref>`
/// bytes to it. The dialog is OS-native (gpui platform layer); the
/// task runs in the background and reports completion via the global
/// dispatcher / task pipeline.
pub fn prompt_save_image_tarball(image_ref: String, _window: &mut Window, cx: &mut App) {
  let suggested = format!("{}.tar", image_ref.replace([':', '/'], "-"));
  let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"));
  let rx = cx.prompt_for_new_path(&cwd, Some(&suggested));
  cx.spawn(async move |cx| {
    if let Ok(Ok(Some(path))) = rx.await {
      cx.update(|cx| {
        services::save_image(image_ref, path, cx);
      });
    }
  })
  .detach();
}

/// Prompt the user for a tarball on disk and POST it to `/images/load`.
pub fn prompt_load_image_tarball(_window: &mut Window, cx: &mut App) {
  let opts = gpui_kit::PathPromptOptions {
    files: true,
    directories: false,
    multiple: false,
    prompt: Some("Open".into()),
  };
  let rx = cx.prompt_for_paths(opts);
  cx.spawn(async move |cx| {
    if let Ok(Ok(Some(paths))) = rx.await
      && let Some(path) = paths.into_iter().next()
    {
      cx.update(|cx| {
        services::load_image(path, cx);
      });
    }
  })
  .detach();
}

/// Ask for a profile, then watch the project until the output is closed.
pub fn open_compose_watch_dialog(project: ComposeProject, window: &mut Window, cx: &mut App) {
  let profile = Field::new("Profile", "", window, cx)
    .hint("Optional. Services update as their files change, until you close the output.");
  let title = format!("Watch {}", project.name);
  let watch = move |mut values: Vec<String>, window: &mut Window, cx: &mut App| {
    let profile = values.pop().filter(|profile| !profile.is_empty());
    open_compose_watch_output(project.clone(), profile, window, cx);
  };
  ask_optional(title, "Watch", vec![profile], watch, window, cx);
}

/// The output and the command that writes it, which ends with this.
struct WatchOutput {
  output: Entity<TerminalView>,
  _watch: Task<()>,
}

impl Render for WatchOutput {
  fn render(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> impl IntoElement {
    div().w_full().h(px(480.)).child(self.output.clone())
  }
}

fn open_compose_watch_output(project: ComposeProject, profile: Option<String>, window: &mut Window, cx: &mut App) {
  let stream = match LogStream::new(120, 40) {
    Ok(stream) => Arc::new(stream),
    Err(err) => {
      services::report_failure(format!("Can't show the output: {err:#}"), cx);
      return;
    }
  };
  let title = format!("Watching {}", project.name);
  let output = cx.new(|cx| WatchOutput {
    _watch: services::compose_watch(project, profile, Arc::clone(&stream), cx),
    output: cx.new(|cx| TerminalView::for_log_stream(stream, cx)),
  });
  DialogShell::new(title).width(900.).show(output, window, cx);
}

/// What a build prints, while it does.
struct BuildOutput(Entity<TerminalView>);

impl Render for BuildOutput {
  fn render(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> impl IntoElement {
    div().w_full().h(px(480.)).child(self.0.clone())
  }
}

pub fn open_build_output_dialog(tag: &str, stream: Arc<LogStream>, window: &mut Window, cx: &mut App) {
  let output = cx.new(|cx| BuildOutput(cx.new(|cx| TerminalView::for_log_stream(stream, cx))));
  DialogShell::new(format!("Building {tag}"))
    .width(900.)
    .show(output, window, cx);
}
