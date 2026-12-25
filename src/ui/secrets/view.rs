//! K8s Secret view: list + detail split.

use std::time::Duration;

use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::{App, Context, Entity, Render, Styled, Window, div, prelude::*, px};
use smol::Timer;

use super::detail::SecretDetail;
use super::list::{SecretList, SecretListEvent};
use crate::services;
use crate::state::{DockerState, Selection, StateChanged, docker_state, settings_state};
use dockside_core::kubernetes::SecretInfo;

pub struct SecretsView {
  docker_state: Entity<DockerState>,
  list: Entity<SecretList>,
  detail: Entity<SecretDetail>,
}

impl SecretsView {
  fn selected(&self, cx: &App) -> Option<SecretInfo> {
    let state = self.docker_state.read(cx);
    if let Selection::Secret {
      ref name,
      ref namespace,
    } = state.selection
    {
      state.get_secret(name, namespace).cloned()
    } else {
      None
    }
  }

  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let docker_state = docker_state(cx);

    let list = cx.new(|cx| SecretList::new(window, cx));
    let detail = cx.new(SecretDetail::new);

    cx.subscribe_in(
      &list,
      window,
      |this, _list, event: &SecretListEvent, _window, cx| match event {
        SecretListEvent::Selected(item) => {
          let already_selected = matches!(
            this.docker_state.read(cx).selection,
            Selection::Secret { ref name, ref namespace } if *name == item.name && *namespace == item.namespace
          );
          if already_selected {
            return;
          }
          this.detail.update(cx, |detail, cx| {
            detail.set_item(item.clone(), cx);
          });
          this.docker_state.update(cx, |state, _cx| {
            state.set_selection(Selection::Secret {
              name: item.name.clone(),
              namespace: item.namespace.clone(),
            });
          });
          cx.notify();
        }
      },
    )
    .detach();

    cx.subscribe_in(
      &docker_state,
      window,
      |this, ds, event: &StateChanged, _w, cx| match event {
        StateChanged::SecretTabRequest {
          name,
          namespace,
          tab: _,
        } => {
          let opt = ds.read(cx).get_secret(name, namespace).cloned();
          if let Some(item) = opt {
            this.docker_state.update(cx, |state, _| {
              state.set_selection(Selection::Secret {
                name: item.name.clone(),
                namespace: item.namespace.clone(),
              });
            });
            cx.notify();
          }
        }
        StateChanged::SecretsUpdated => {
          let key = if let Selection::Secret {
            ref name,
            ref namespace,
          } = this.docker_state.read(cx).selection
          {
            Some((name.clone(), namespace.clone()))
          } else {
            None
          };
          if let Some((name, namespace)) = key {
            let opt = ds.read(cx).get_secret(&name, &namespace).cloned();
            if let Some(item) = opt {
              this.detail.update(cx, |detail, dcx| {
                detail.update_item(item, dcx);
              });
            } else {
              this.docker_state.update(cx, |s, _| s.set_selection(Selection::None));
            }
          }
          cx.notify();
        }
        _ => {}
      },
    )
    .detach();

    let refresh_interval = settings_state(cx).read(cx).settings.container_refresh_interval.max(5);
    cx.spawn(async move |_this, cx| {
      loop {
        Timer::after(Duration::from_secs(refresh_interval)).await;
        cx.update(services::refresh_secrets);
      }
    })
    .detach();

    services::refresh_secrets(cx);
    services::refresh_namespaces(cx);

    Self {
      docker_state,
      list,
      detail,
    }
  }
}

impl Render for SecretsView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let colors = cx.theme().colors;
    let has_selection = self.selected(cx).is_some();

    div()
      .size_full()
      .flex()
      .overflow_hidden()
      .child(
        div()
          .when(has_selection, |el| {
            el.w(px(320.)).border_r_1().border_color(colors.border)
          })
          .when(!has_selection, gpui_kit::Styled::flex_1)
          .h_full()
          .flex_shrink_0()
          .overflow_hidden()
          .child(self.list.clone()),
      )
      .when(has_selection, |el| {
        el.child(div().flex_1().h_full().overflow_hidden().child(self.detail.clone()))
      })
  }
}
