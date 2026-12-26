use gpui_kit::App;

use crate::services::with_cluster;
use crate::state::{LoadState, StateChanged, docker_state};

pub fn refresh_namespaces(cx: &mut App) {
  let state = docker_state(cx);
  let generation = state.read(cx).kube_context_generation;
  let work = with_cluster(cx, move |client| async move { client.list_namespaces().await });
  cx.spawn(async move |cx| {
    // Someone allowed into one namespace may not be allowed to list them all.
    // Keep what is known; the object lists report real connection problems.
    let result = work.await.unwrap_or_else(|e| Err(e.into()));
    cx.update(|cx| {
      let selected = selected_namespace(cx);
      let is_gone = match (&result, &selected) {
        (Ok(namespaces), Some(selected)) => !namespaces.iter().any(|namespace| namespace.name == *selected),
        _ => false,
      };
      if is_gone && state.read(cx).kube_context_generation == generation {
        set_namespace("all".into(), cx);
      }
      state.update(cx, |state, cx| {
        if state.kube_context_generation != generation {
          return;
        }
        match result {
          Ok(namespaces) => state.set_namespaces(namespaces),
          Err(err) => state.namespaces_state = LoadState::Error(format!("{err:#}")),
        }
        cx.emit(StateChanged::NamespacesUpdated);
      });
    });
  })
  .detach();
}

/// The namespace shown, or `None` for all of them.
pub fn selected_namespace(cx: &App) -> Option<String> {
  let namespace = &docker_state(cx).read(cx).selected_namespace;
  (namespace != "all").then(|| namespace.clone())
}

/// Show one namespace, or all of them for `all`.
pub fn set_namespace(namespace: String, cx: &mut App) {
  crate::services::change_settings(cx, |settings| {
    settings.kube_namespace = if namespace == "all" {
      String::new()
    } else {
      namespace.clone()
    };
  });
  docker_state(cx).update(cx, |state, cx| {
    state.set_selected_namespace(namespace);
    cx.emit(StateChanged::NamespacesUpdated);
  });
  super::refresh_all_kinds(cx);
}
