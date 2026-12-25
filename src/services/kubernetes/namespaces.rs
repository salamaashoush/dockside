use gpui_kit::App;

use crate::services::with_cluster;
use crate::state::{StateChanged, docker_state};

pub fn refresh_namespaces(cx: &mut App) {
  let state = docker_state(cx);
  let generation = state.read(cx).kube_context_generation;
  let work = with_cluster(cx, move |client| async move { client.list_namespaces().await });
  cx.spawn(async move |cx| {
    // Someone allowed into one namespace may not be allowed to list them all.
    // Keep what is known; the object lists report real connection problems.
    let Ok(Ok(namespaces)) = work.await else { return };
    cx.update(|cx| {
      state.update(cx, |state, cx| {
        if state.kube_context_generation != generation {
          return;
        }
        state.set_namespaces(namespaces.into_iter().map(|namespace| namespace.name).collect());
        cx.emit(StateChanged::NamespacesUpdated);
      });
    });
  })
  .detach();
}

/// Show one namespace, or all of them for `all`.
pub fn set_namespace(namespace: String, cx: &mut App) {
  docker_state(cx).update(cx, |state, cx| {
    state.set_selected_namespace(namespace);
    cx.emit(StateChanged::NamespacesUpdated);
  });
  super::refresh_all_kinds(cx);
}
