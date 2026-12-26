use dockside_core::kubernetes::{HelmRelease, roll_back_release, uninstall_release};
use gpui_kit::{App, Task};

use crate::services::{Tokio, current_session, finish_operation, selected_namespace, start_task, with_cluster};
use crate::state::{LoadState, StateChanged, docker_state};

pub fn refresh_releases(cx: &mut App) {
  let state = docker_state(cx);
  let generation = state.read(cx).kube_context_generation;
  let namespace = selected_namespace(cx);
  let requested = namespace.clone();
  state.update(cx, |state, cx| {
    if matches!(state.releases_state, LoadState::NotLoaded) {
      state.releases_state = LoadState::Loading;
      cx.emit(StateChanged::ReleasesUpdated);
    }
  });
  let listing = with_cluster(cx, move |client| async move {
    client.list_releases(namespace.as_deref()).await
  });
  cx.spawn(async move |cx| {
    let result = listing.await.unwrap_or_else(|err| Err(err.into()));
    cx.update(|cx| {
      // The user moved on to another cluster or namespace meanwhile.
      if state.read(cx).kube_context_generation != generation || selected_namespace(cx) != requested {
        return;
      }
      state.update(cx, |state, cx| {
        match result {
          Ok(releases) => {
            state.releases = releases;
            state.releases_state = LoadState::Loaded;
          }
          Err(err) => state.releases_state = LoadState::Error(format!("{err:#}")),
        }
        cx.emit(StateChanged::ReleasesUpdated);
      });
    });
  })
  .detach();
}

/// Releases are kept in secrets, one of which changed. Nothing is listed
/// before someone looked.
pub(super) fn refresh_known_releases(cx: &mut App) {
  if !matches!(docker_state(cx).read(cx).releases_state, LoadState::NotLoaded) {
    refresh_releases(cx);
  }
}

pub fn release_values(release: &HelmRelease, cx: &mut App) -> Task<anyhow::Result<String>> {
  let (namespace, name, revision) = (release.namespace.clone(), release.name.clone(), release.revision());
  let work = with_cluster(cx, move |client| async move {
    client.release_values(&namespace, &name, revision).await
  });
  cx.spawn(async move |_| work.await.unwrap_or_else(|err| Err(err.into())))
}

pub fn release_manifest(release: &HelmRelease, cx: &mut App) -> Task<anyhow::Result<String>> {
  let (namespace, name, revision) = (release.namespace.clone(), release.name.clone(), release.revision());
  let work = with_cluster(cx, move |client| async move {
    client.release_manifest(&namespace, &name, revision).await
  });
  cx.spawn(async move |_| work.await.unwrap_or_else(|err| Err(err.into())))
}

pub fn roll_back(namespace: String, name: String, revision: u32, cx: &mut App) {
  let task = start_task(cx, format!("Rolling back {name}"));
  let (done, failed) = (
    format!("{name} is as it was at revision {revision}"),
    format!("Couldn't roll back {name}"),
  );
  let session = current_session(cx);
  let work = Tokio::spawn(cx, async move {
    roll_back_release(&session, &namespace, &name, revision).await
  });
  finish_operation(cx, task, work, done, failed, |(), cx| refresh_releases(cx));
}

pub fn uninstall(namespace: String, name: String, cx: &mut App) {
  let task = start_task(cx, format!("Uninstalling {name}"));
  let (done, failed) = (format!("Uninstalled {name}"), format!("Couldn't uninstall {name}"));
  let session = current_session(cx);
  let work = Tokio::spawn(cx, async move { uninstall_release(&session, &namespace, &name).await });
  finish_operation(cx, task, work, done, failed, |(), cx| refresh_releases(cx));
}
