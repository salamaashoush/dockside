//! Docker resources on the shared resource screen, under a header that names
//! the engine they belong to.

pub mod build_image;
mod container_dialogs;
pub(crate) mod containers;
pub mod create_container;
pub mod create_network;
pub mod create_volume;
pub(crate) mod images;
pub mod lint_report;
mod networks;
mod projects;
pub mod pull_image;
pub mod push_image;
pub mod registry;
pub mod tag_image;
mod volume_dialogs;
pub(crate) mod volumes;

use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Sizable, button::Button};
use gpui_kit::{
  AnyElement, App, Context, Entity, IntoElement, Render, SharedString, Subscription, Window, div, prelude::*,
};

use crate::assets::AppIcon;
use crate::services;
use crate::state::{CurrentView, FavoriteRef, StateChanged, docker_state};
use crate::ui::components::{Tone, header_title, render_page_header, status_dot};
use crate::ui::resource::{Action, Resource, ResourceScreen};

pub struct DockerPage<R: Resource> {
  title: &'static str,
  /// Shown between the header and the list.
  above: Option<fn(&App) -> AnyElement>,
  content: Entity<ResourceScreen<R>>,
  _state: Subscription,
}

impl<R: Resource> DockerPage<R> {
  pub fn new(title: &'static str, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    Self {
      title,
      above: None,
      content: cx.new(|cx| ResourceScreen::new(window, cx)),
      _state: cx.subscribe(&docker_state(cx), |_, _, event, cx| {
        if matches!(
          event,
          StateChanged::MachinesUpdated
            | StateChanged::RuntimeSwitched { .. }
            | StateChanged::Loading
            | StateChanged::ContainerDetailsUpdated
        ) {
          cx.notify();
        }
      }),
    }
  }
}

impl<R: Resource> DockerPage<R> {
  #[must_use]
  pub fn above(mut self, content: fn(&App) -> AnyElement) -> Self {
    self.above = Some(content);
    self
  }
}

impl<R: Resource> Render for DockerPage<R> {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    div()
      .size_full()
      .flex()
      .flex_col()
      .child(render_page_header(
        header_title(self.title, "", cx),
        engine_selector(cx),
        cx,
      ))
      .children(self.above.map(|above| above(cx)))
      .child(div().flex_1().min_h_0().child(self.content.clone()))
  }
}

/// Shows which engine the page belongs to and switches to another.
pub(crate) fn engine_selector(cx: &App) -> impl IntoElement + use<> {
  let state = docker_state(cx).read(cx);
  let tone = if state.docker_info.is_some() {
    Tone::Success
  } else if state.docker_error.is_some() {
    Tone::Danger
  } else {
    Tone::Neutral
  };
  let current = services::active_machine(cx);
  let label: SharedString = match (&current, &state.docker_info) {
    (Some(id), _) => id.name().to_string().into(),
    (None, Some(info)) => info.name.clone().into(),
    (None, None) => "Not connected".into(),
  };
  let engines: Vec<_> = state
    .machines
    .iter()
    .map(|machine| (machine.id(), machine.is_running()))
    .collect();

  gpui_kit::component::h_flex().gap_2().child(status_dot(tone, cx)).child(
    Button::new("engine-selector")
      .label(label)
      .icon(AppIcon::Machine)
      .outline()
      .small()
      .dropdown_caret(true)
      .dropdown_menu(move |mut menu, _, _| {
        for (id, is_running) in engines.clone() {
          let label = if is_running {
            id.name().to_string()
          } else {
            format!("{} (stopped)", id.name())
          };
          menu = menu.item(
            PopupMenuItem::new(label)
              .checked(current.as_ref() == Some(&id))
              .disabled(!is_running)
              .on_click(move |_, _, cx| services::switch_runtime(&id, cx)),
          );
        }
        menu
          .separator()
          .item(PopupMenuItem::new("Manage machines…").on_click(|_, _, cx| {
            services::set_view(CurrentView::Machines, cx);
          }))
      }),
  )
}

fn copy_action(label: &'static str, text: String) -> Action {
  Action::new(label, AppIcon::Copy, move |_, cx| {
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text.clone()));
  })
}

fn pin_action(favorite: FavoriteRef, cx: &App) -> Action {
  let label = if services::is_favorite(&favorite, cx) {
    "Unpin from dashboard"
  } else {
    "Pin to dashboard"
  };
  Action::new(label, gpui_kit::component::IconName::Star, move |_, cx| {
    services::toggle_favorite(favorite.clone(), cx);
  })
}

/// Seconds since the epoch, so that newer sorts after older.
pub(crate) fn created_cell(created: Option<jiff::Timestamp>) -> crate::ui::resource::Cell {
  let age = dockside_core::kubernetes::Age::since_unix(created.map(jiff::Timestamp::as_second));
  crate::ui::resource::Cell::Ranked(age.to_string().into(), age.seconds())
}

fn muted(cx: &App) -> gpui_kit::Hsla {
  cx.theme().muted_foreground
}
