use std::marker::PhantomData;

use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::{
  ActiveTheme, Disableable, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{App, Context, Entity, Render, Subscription, Task, Window, div, prelude::*};

use crate::services;
use crate::state::{ObjectRef, StoredObject};
use crate::ui::components::render_loading;
use crate::ui::resource::{Pane, message};

/// Edit an object as YAML and apply it.
pub(super) struct YamlPane<T> {
  object: ObjectRef,
  editor: Entity<EditorState>,
  /// The text as last read from the cluster; `None` until it arrives.
  saved: Option<String>,
  error: Option<String>,
  applying: bool,
  load: Task<()>,
  _changed: Subscription,
  _kind: PhantomData<T>,
}

impl<T: StoredObject> YamlPane<T> {
  pub fn open(object: ObjectRef, window: &mut Window, cx: &mut App) -> Pane {
    let view = cx.new(|cx| {
      let editor = cx.new(|cx| {
        EditorState::new(window, cx)
          .language("yaml")
          .line_number(true)
          .searchable(true)
          .soft_wrap(false)
      });
      let mut pane = Self {
        object,
        _changed: cx.subscribe(&editor, |_, _, event, cx| {
          if matches!(event, InputEvent::Change) {
            cx.notify();
          }
        }),
        editor,
        saved: None,
        error: None,
        applying: false,
        load: Task::ready(()),
        _kind: PhantomData,
      };
      pane.reload(window, cx);
      pane
    });
    let dirty = view.clone();
    Pane::new(view).dirty_when(move |cx| dirty.read(cx).is_dirty(cx))
  }

  fn is_dirty(&self, cx: &App) -> bool {
    self
      .saved
      .as_ref()
      .is_some_and(|saved| *self.editor.read(cx).text() != *saved)
  }

  fn reload(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let yaml = services::object_yaml::<T>(&self.object, cx);
    self.load = cx.spawn_in(window, async move |this, cx| {
      let result = yaml.await;
      this
        .update_in(cx, |this, window, cx| {
          match result {
            Ok(yaml) => {
              this
                .editor
                .update(cx, |editor, cx| editor.set_value(yaml.clone(), window, cx));
              this.saved = Some(yaml);
              this.error = None;
            }
            Err(err) => this.error = Some(format!("{err:#}")),
          }
          cx.notify();
        })
        .ok();
    });
  }

  fn apply(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.applying = true;
    let yaml = self.editor.read(cx).text().to_string();
    let (view, window_handle) = (cx.weak_entity(), window.window_handle());
    services::apply_object_yaml::<T>(&self.object, yaml, cx, move |applied, cx| {
      window_handle
        .update(cx, |_, window, cx| {
          view.update(cx, |this, cx| {
            this.applying = false;
            if applied {
              // Pick up what the server filled in and the new version.
              this.reload(window, cx);
            }
            cx.notify();
          })
        })
        .ok();
    });
    cx.notify();
  }
}

impl<T: StoredObject> Render for YamlPane<T> {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    if self.saved.is_none() {
      return match &self.error {
        Some(err) => message(
          gpui_kit::component::IconName::CircleX,
          "Couldn't load YAML",
          err.clone(),
          cx,
        ),
        None => div().size_full().child(render_loading("YAML", cx)),
      };
    }
    let dirty = self.is_dirty(cx);
    v_flex()
      .size_full()
      .child(
        h_flex()
          .flex_shrink_0()
          .gap_2()
          .px_4()
          .py_2()
          .border_b_1()
          .border_color(cx.theme().border)
          .child(
            div()
              .flex_1()
              .text_sm()
              .text_color(cx.theme().muted_foreground)
              .child(if dirty { "Edited" } else { "Matches the cluster" }),
          )
          .child(
            Button::new("yaml-revert")
              .label(if dirty { "Discard changes" } else { "Reload" })
              .ghost()
              .small()
              .disabled(self.applying)
              .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
          )
          .child(
            Button::new("yaml-apply")
              .label("Apply")
              .primary()
              .small()
              .loading(self.applying)
              .disabled(!dirty || self.applying)
              .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
          ),
      )
      .child(
        div()
          .flex_1()
          .min_h_0()
          .child(Editor::new(&self.editor).size_full().appearance(false)),
      )
  }
}
