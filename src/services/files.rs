//! Files of containers, volumes and machines.

use std::path::PathBuf;

use dockside_core::files::FileHost;
use gpui_kit::{App, Task};
use tokio::task::JoinError;

use super::gpui_tokio::Tokio;
use super::{finish_operation_with, start_task, with_docker};

/// Whose files they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePlace {
  Container(String),
  Volume(String),
  Machine(String),
}

fn with_files<F, Fut, R>(place: &FilePlace, cx: &mut App, work: F) -> Task<Result<anyhow::Result<R>, JoinError>>
where
  F: FnOnce(FileHost) -> Fut + Send + 'static,
  Fut: Future<Output = anyhow::Result<R>> + Send,
  R: Send + 'static,
{
  match place.clone() {
    FilePlace::Container(id) => with_docker(cx, |docker| work(FileHost::Container { docker, id })),
    FilePlace::Volume(name) => with_docker(cx, |docker| work(FileHost::Volume { docker, name })),
    FilePlace::Machine(name) => Tokio::spawn(cx, async move { work(FileHost::Machine { name }).await }),
  }
}

pub fn ask_files<F, Fut, R>(place: &FilePlace, cx: &mut App, work: F) -> Task<anyhow::Result<R>>
where
  F: FnOnce(FileHost) -> Fut + Send + 'static,
  Fut: Future<Output = anyhow::Result<R>> + Send,
  R: Send + 'static,
{
  let answer = with_files(place, cx, work);
  cx.spawn(async move |_| answer.await?)
}

/// Copy files of this computer into `folder`.
pub fn upload_files(
  place: &FilePlace,
  sources: Vec<PathBuf>,
  folder: String,
  then: impl FnOnce(&mut App) + 'static,
  cx: &mut App,
) {
  let what = match sources.as_slice() {
    [source] => source.file_name().unwrap_or_default().to_string_lossy().into_owned(),
    sources => format!("{} files", sources.len()),
  };
  let task = start_task(cx, format!("Copying {what} to {folder}"));
  let (done, failed) = (
    format!("Copied {what} to {folder}"),
    format!("Couldn't copy {what} to {folder}"),
  );
  let work = with_files(place, cx, move |files| async move {
    for source in sources {
      files.upload(source, &folder).await?;
    }
    Ok(())
  });
  // Some may have been copied before one failed.
  finish_operation_with(cx, task, work, done, failed, |_, cx| then(cx));
}

/// Copy files into a folder of this computer and show them there.
pub fn download_files(place: &FilePlace, paths: Vec<String>, folder: PathBuf, cx: &mut App) {
  let what = match paths.as_slice() {
    [path] => path.rsplit('/').next().unwrap_or(path).to_string(),
    paths => format!("{} files", paths.len()),
  };
  let task = start_task(cx, format!("Copying {what} to this computer"));
  let (done, failed) = (
    format!("Copied {what} to {}", folder.display()),
    format!("Couldn't copy {what}"),
  );
  let work = with_files(place, cx, move |files| async move {
    let mut last = None;
    for path in paths {
      last = Some(files.download(&path, folder.clone()).await?);
    }
    Ok(last)
  });
  finish_operation_with(cx, task, work, done, failed, |copied, cx| {
    if let Some(path) = copied.flatten() {
      cx.reveal_path(&path);
    }
  });
}
