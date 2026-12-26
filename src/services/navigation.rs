//! View and tab navigation functions

use gpui_kit::App;

use super::FilePlace;
use crate::state::{CurrentView, DetailTab, ObjectRef, Selection, StateChanged, docker_state, settings_state};
use dockside_core::colima::MachineId;

/// Set the current view
pub fn set_view(view: CurrentView, cx: &mut App) {
  let state = docker_state(cx);
  state.update(cx, |state, cx| {
    state.set_view(view);
    cx.emit(StateChanged::ViewChanged);
  });

  settings_state(cx).update(cx, |state, _| {
    if state.settings.last_view != view {
      state.settings.last_view = view;
      if let Err(e) = state.settings.save() {
        tracing::warn!("Failed to persist last view: {e}");
      }
    }
  });
}

/// Switch to Containers with `id` selected so its detail pane opens.
pub fn open_container(id: &str, cx: &mut App) {
  let state = docker_state(cx);
  let info = state.read(cx).containers.iter().find(|c| c.id == id).cloned();
  state.update(cx, |s, cx| {
    s.set_view(CurrentView::Containers);
    if let Some(c) = info {
      s.set_selection(Selection::Container(c));
    }
    cx.emit(StateChanged::ViewChanged);
    cx.emit(StateChanged::SelectionChanged);
  });
}

/// Reopen the view that was showing when the app last closed, unless its
/// feature has since been turned off.
pub fn restore_last_view(cx: &mut App) {
  let settings = &settings_state(cx).read(cx).settings;
  let view = if settings.starts_on_dashboard {
    CurrentView::Dashboard
  } else {
    settings.last_view
  };
  let namespace = settings.kube_namespace.clone();
  if view.is_kubernetes() && !settings.kubernetes_enabled {
    return;
  }
  docker_state(cx).update(cx, |state, cx| {
    if !namespace.is_empty() {
      state.set_selected_namespace(namespace);
    }
    state.set_view(view);
    cx.emit(StateChanged::ViewChanged);
  });
}

/// Show one container with `tab` open, whatever view is open now.
pub fn open_container_tab(id: &str, tab: DetailTab, cx: &mut App) {
  docker_state(cx).update(cx, |state, _| state.requested_tab = Some((id.to_string(), tab)));
  open_container(id, cx);
}

/// The tab something asked to open for the resource with this key, once.
pub fn take_requested_tab(key: &str, cx: &mut App) -> Option<DetailTab> {
  docker_state(cx).update(cx, |state, _| {
    state
      .requested_tab
      .take_if(|(requested, _)| requested == key)
      .map(|(_, tab)| tab)
  })
}

/// Open a shell in a folder of a container or machine. Volumes have none.
pub fn open_shell_in(place: &FilePlace, folder: String, cx: &mut App) {
  let (FilePlace::Container(key) | FilePlace::Machine(key)) = place else {
    return;
  };
  docker_state(cx).update(cx, |state, _| state.requested_folder = Some((key.clone(), folder)));
  match place {
    FilePlace::Container(id) => open_container_tab(id, DetailTab::Terminal, cx),
    FilePlace::Machine(name) => open_machine_tab(name, DetailTab::Terminal, cx),
    FilePlace::Volume(_) => {}
  }
}

/// The folder something asked to open a shell in, once.
pub fn take_requested_folder(place: &str, cx: &mut App) -> Option<String> {
  docker_state(cx).update(cx, |state, _| {
    state
      .requested_folder
      .take_if(|(requested, _)| requested == place)
      .map(|(_, folder)| folder)
  })
}

/// Open a tab of a machine in the current view.
pub fn open_machine_tab(name: &str, tab: DetailTab, cx: &mut App) {
  docker_state(cx).update(cx, |state, _| state.requested_tab = Some((name.to_string(), tab)));
  set_selection(Selection::Machine(MachineId::Colima(name.to_string())), cx);
}

pub fn open_node(name: &str, cx: &mut App) {
  docker_state(cx).update(cx, |state, cx| {
    state.set_view(CurrentView::Nodes);
    state.set_selection(Selection::Node(name.to_string()));
    cx.emit(StateChanged::ViewChanged);
    cx.emit(StateChanged::SelectionChanged);
  });
}

/// Select something in the view that is open now.
pub fn set_selection(selection: Selection, cx: &mut App) {
  docker_state(cx).update(cx, |state, cx| {
    state.set_selection(selection);
    cx.emit(StateChanged::SelectionChanged);
  });
}

/// Show something of Docker's, whatever view is open now.
fn show(view: CurrentView, selection: Selection, cx: &mut App) {
  docker_state(cx).update(cx, |state, cx| {
    state.set_view(view);
    state.set_selection(selection);
    cx.emit(StateChanged::ViewChanged);
    cx.emit(StateChanged::SelectionChanged);
  });
}

pub fn open_image(id: &str, cx: &mut App) {
  let images = &docker_state(cx).read(cx).images;
  if let Some(image) = images.iter().find(|image| image.id == id).cloned() {
    show(CurrentView::Images, Selection::Image(image), cx);
  }
}

pub fn open_volume(name: String, cx: &mut App) {
  show(CurrentView::Volumes, Selection::Volume(name), cx);
}

pub fn open_network(name: &str, cx: &mut App) {
  let networks = &docker_state(cx).read(cx).networks;
  if let Some(id) = networks
    .iter()
    .find(|network| network.name == name)
    .map(|n| n.id.clone())
  {
    show(CurrentView::Networks, Selection::Network(id), cx);
  }
}

pub fn open_project(name: String, cx: &mut App) {
  show(CurrentView::Compose, Selection::Project(name), cx);
}

/// Show one Kubernetes object, whatever view is open now.
pub fn open_object(object: &ObjectRef, tab: DetailTab, cx: &mut App) {
  docker_state(cx).update(cx, |state, cx| {
    state.set_view(object.view());
    state.set_selection(object.selection());
    state.requested_tab = Some((object.key(), tab));
    cx.emit(StateChanged::ViewChanged);
    cx.emit(StateChanged::SelectionChanged);
  });
}
