use dockside_core::kubernetes::{NodeInfo, NodeTaint, is_reserved_node_label};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{
  ActiveTheme, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{App, Context, Entity, Render, SharedString, Subscription, Window, div, prelude::*};

use crate::assets::AppIcon;
use crate::services;
use crate::state::docker_state;
use crate::ui::resource::{Pane, message, pane_scroll, pane_toolbar};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tags {
  Labels,
  Taints,
}

const EFFECTS: [&str; 3] = ["NoSchedule", "PreferNoSchedule", "NoExecute"];

/// The labels or taints of a node, which pods use to choose where to run.
pub(super) struct NodeTagsPane {
  node: String,
  tags: Tags,
  key: Entity<InputState>,
  value: Entity<InputState>,
  effect: &'static str,
  _state: Subscription,
}

impl NodeTagsPane {
  pub fn open(node: String, tags: Tags, window: &mut Window, cx: &mut App) -> Pane {
    Pane::new(cx.new(|cx| Self {
      node,
      tags,
      key: cx.new(|cx| InputState::new(window, cx).placeholder("Key")),
      value: cx.new(|cx| InputState::new(window, cx).placeholder("Value")),
      effect: EFFECTS[0],
      _state: cx.subscribe(&docker_state(cx), |_, _, _, cx| cx.notify()),
    }))
  }

  fn node<'a>(&self, cx: &'a App) -> Option<&'a NodeInfo> {
    docker_state(cx).read(cx).get_node(&self.node)
  }

  fn add(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let read = |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().to_string();
    let (key, value) = (read(&self.key, cx), read(&self.value, cx));
    if key.is_empty() {
      self.key.update(cx, |input, cx| input.focus(window, cx));
      return;
    }
    match self.tags {
      Tags::Labels => services::set_node_labels(self.node.clone(), vec![(key, value)], Vec::new(), cx),
      Tags::Taints => {
        let Some(node) = self.node(cx) else { return };
        let effect = self.effect.to_string();
        // A node has one taint for each key and effect.
        let mut taints = node.taints.clone();
        taints.retain(|taint| taint.key != key || taint.effect != effect);
        taints.push(NodeTaint { key, value, effect });
        services::set_node_taints(self.node.clone(), taints, cx);
      }
    }
    for input in [&self.key, &self.value] {
      input.update(cx, |input, cx| input.set_value("", window, cx));
    }
  }

  /// Each tag's text, and how to remove it if that is allowed.
  fn rows(&self, cx: &App) -> Vec<(String, Option<Remove>)> {
    let Some(node) = self.node(cx) else {
      return Vec::new();
    };
    match self.tags {
      Tags::Labels => node
        .labels
        .iter()
        .map(|(key, value)| {
          let remove = (!is_reserved_node_label(key)).then(|| Remove::Label(key.clone()));
          (format!("{key}={value}"), remove)
        })
        .collect(),
      Tags::Taints => node
        .taints
        .iter()
        .map(|taint| (taint.display(), Some(Remove::Taint(taint.clone()))))
        .collect(),
    }
  }

  fn remove(&self, tag: &Remove, cx: &mut App) {
    match tag {
      Remove::Label(key) => services::set_node_labels(self.node.clone(), Vec::new(), vec![key.clone()], cx),
      Remove::Taint(taint) => {
        let Some(node) = self.node(cx) else { return };
        let mut taints = node.taints.clone();
        taints.retain(|other| other != taint);
        services::set_node_taints(self.node.clone(), taints, cx);
      }
    }
  }

  fn render_effect_picker(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let view = cx.entity();
    let current = self.effect;
    Button::new("effect")
      .label(current)
      .outline()
      .small()
      .dropdown_caret(true)
      .dropdown_menu(move |mut menu, _, _| {
        for effect in EFFECTS {
          let view = view.clone();
          menu = menu.item(
            PopupMenuItem::new(effect)
              .checked(effect == current)
              .on_click(move |_, _, cx| {
                view.update(cx, |this, cx| {
                  this.effect = effect;
                  cx.notify();
                });
              }),
          );
        }
        menu
      })
  }
}

#[derive(Debug, Clone)]
enum Remove {
  Label(String),
  Taint(NodeTaint),
}

impl Render for NodeTagsPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let rows = self.rows(cx);
    let body = if rows.is_empty() {
      message(
        IconName::Info,
        "No taints",
        "Any pod may run on this node. A taint keeps away pods that don't tolerate it.",
        cx,
      )
      .into_any_element()
    } else {
      let theme = cx.theme();
      let (mono, muted) = (theme.mono_font_family.clone(), theme.muted_foreground);
      let rows: Vec<_> = rows
        .into_iter()
        .map(|(text, remove)| {
          h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .child(
              div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_sm()
                .font_family(mono.clone())
                .when(remove.is_none(), |el| el.text_color(muted))
                .child(text.clone()),
            )
            .map(|row| match remove {
              None => row.child(div().text_xs().text_color(muted).child("Set by Kubernetes")),
              Some(tag) => row.child(
                Button::new(SharedString::from(format!("remove-{text}")))
                  .icon(IconName::Close)
                  .ghost()
                  .xsmall()
                  .tooltip(format!("Remove {text}"))
                  .on_click(cx.listener(move |this, _, _, cx| this.remove(&tag, cx))),
              ),
            })
        })
        .collect();
      pane_scroll("tags", v_flex().children(rows)).into_any_element()
    };
    v_flex()
      .size_full()
      .child(
        pane_toolbar(cx)
          .gap_2()
          .child(div().flex_1().child(Input::new(&self.key).small()))
          .child(div().flex_1().child(Input::new(&self.value).small()))
          .when(self.tags == Tags::Taints, |el| el.child(self.render_effect_picker(cx)))
          .child(
            Button::new("add-tag")
              .label("Add")
              .icon(AppIcon::Plus)
              .outline()
              .small()
              .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
          ),
      )
      .child(div().flex_1().min_h_0().child(body))
  }
}
