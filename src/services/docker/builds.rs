use dockside_core::docker::BuildStatus;
use gpui_kit::{App, Task};

use crate::services::ask_docker;
use crate::state::{LoadState, StateChanged, docker_state};

pub fn refresh_builds(cx: &mut App) {
  super::refresh_list(
    cx,
    |docker| async move { docker.list_builds().await },
    |state| (&mut state.builds, &mut state.builds_state),
    StateChanged::BuildsUpdated,
  );
}

/// A build ended. Nothing is listed before someone looked.
pub(super) fn refresh_known_builds(cx: &mut App) {
  if !matches!(docker_state(cx).read(cx).builds_state, LoadState::NotLoaded) {
    refresh_builds(cx);
  }
}

/// Learn all about a build, unless that is known. It only changes while it
/// runs.
pub fn inspect_build(id: String, cx: &mut App) {
  let state = docker_state(cx).read(cx);
  let is_running = state
    .builds
    .iter()
    .any(|build| build.id == id && build.status == BuildStatus::Running);
  if !is_running && matches!(state.build_details.get(&id), Some(Ok(_))) {
    return;
  }
  let asked = id.clone();
  let details = ask_docker(cx, move |docker| async move { docker.inspect_build(&asked).await });
  cx.spawn(async move |cx| {
    let details = details.await.map_err(|err| format!("{err:#}"));
    cx.update(|cx| {
      docker_state(cx).update(cx, |state, cx| {
        state.build_details.insert(id, details);
        cx.emit(StateChanged::BuildsUpdated);
      });
    });
  })
  .detach();
}

pub fn build_log(id: String, cx: &mut App) -> Task<anyhow::Result<String>> {
  ask_docker(cx, move |docker| async move { docker.build_log(&id).await })
}
