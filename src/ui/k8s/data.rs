use std::collections::HashSet;

use dockside_core::kubernetes::K8sKind;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{
  ActiveTheme, Disableable, Icon, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  App, ClipboardItem, Context, Entity, Render, SharedString, Subscription, Task, Window, div, prelude::*,
};

use crate::assets::AppIcon;
use crate::services;
use crate::state::ObjectRef;
use crate::ui::components::render_loading;
use crate::ui::resource::{Pane, message, pane_scroll, section_title};

/// A fixed-width mask, so it does not give away the length.
const MASK: &str = "••••••••••••";

struct Entry {
  key: String,
  value: String,
  /// Config map values can be edited in place.
  editor: Option<Entity<TextareaState>>,
}

/// Keys and values of a secret or config map.
pub(super) struct DataPane {
  object: ObjectRef,
  entries: Option<Vec<Entry>>,
  error: Option<String>,
  revealed: HashSet<String>,
  saving: bool,
  load: Task<()>,
  changes: Vec<Subscription>,
}

impl DataPane {
  pub fn open(object: ObjectRef, window: &mut Window, cx: &mut App) -> Pane {
    let view = cx.new(|cx| {
      let mut pane = Self {
        object,
        entries: None,
        error: None,
        revealed: HashSet::new(),
        saving: false,
        load: Task::ready(()),
        changes: Vec::new(),
      };
      pane.reload(window, cx);
      pane
    });
    let dirty = view.clone();
    Pane::new(view).dirty_when(move |cx| dirty.read(cx).is_dirty(cx))
  }

  fn is_secret(&self) -> bool {
    self.object.kind == K8sKind::Secret
  }

  fn is_dirty(&self, cx: &App) -> bool {
    self.entries.iter().flatten().any(|entry| {
      entry
        .editor
        .as_ref()
        .is_some_and(|editor| *editor.read(cx).text() != entry.value)
    })
  }

  fn reload(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let data = services::object_data(&self.object, cx);
    self.load = cx.spawn_in(window, async move |this, cx| {
      let result = data.await;
      this
        .update_in(cx, |this, window, cx| {
          match result {
            Ok(data) => this.set_entries(data, window, cx),
            Err(err) => this.error = Some(format!("{err:#}")),
          }
          cx.notify();
        })
        .ok();
    });
  }

  fn set_entries(&mut self, data: Vec<(String, String)>, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.error = None;
    self.changes.clear();
    let editable = !self.is_secret();
    let entries = data
      .into_iter()
      .map(|(key, value)| {
        let editor = editable.then(|| {
          let editor = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).soft_wrap(true);
            state.set_value(value.clone(), window, cx);
            state
          });
          self.changes.push(cx.subscribe(&editor, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
              cx.notify();
            }
          }));
          editor
        });
        Entry { key, value, editor }
      })
      .collect();
    self.entries = Some(entries);
  }

  fn save(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.saving = true;
    let data = self
      .entries
      .iter()
      .flatten()
      .map(|entry| {
        let value = entry
          .editor
          .as_ref()
          .map_or_else(|| entry.value.clone(), |editor| editor.read(cx).text().to_string());
        (entry.key.clone(), value)
      })
      .collect();
    let (view, window_handle) = (cx.weak_entity(), window.window_handle());
    services::apply_configmap_data(&self.object, data, cx, move |saved, cx| {
      window_handle
        .update(cx, |_, window, cx| {
          view.update(cx, |this, cx| {
            this.saving = false;
            if saved {
              this.reload(window, cx);
            }
            cx.notify();
          })
        })
        .ok();
    });
    cx.notify();
  }

  fn toggle_reveal(&mut self, key: &str, cx: &mut Context<'_, Self>) {
    if !self.revealed.remove(key) {
      self.revealed.insert(key.to_string());
    }
    cx.notify();
  }

  fn render_entry(&self, entry: &Entry, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let revealed = !self.is_secret() || self.revealed.contains(&entry.key);
    let (reveal_key, value) = (entry.key.clone(), entry.value.clone());
    let editor = entry.editor.clone();
    let copied = editor.clone();
    v_flex()
      .gap_2()
      .child(
        h_flex()
          .gap_1()
          .child(div().flex_1().min_w_0().child(section_title(entry.key.clone())))
          .when(self.is_secret(), |el| {
            el.child(
              Button::new(SharedString::from(format!("reveal-{}", entry.key)))
                .label(if revealed { "Hide" } else { "Reveal" })
                .ghost()
                .xsmall()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_reveal(&reveal_key, cx))),
            )
          })
          .child(
            Button::new(SharedString::from(format!("copy-{}", entry.key)))
              .icon(Icon::new(AppIcon::Copy))
              .ghost()
              .xsmall()
              .tooltip("Copy value")
              .on_click(move |_, _, cx| {
                let text = copied
                  .as_ref()
                  .map_or_else(|| value.clone(), |editor| editor.read(cx).text().to_string());
                cx.write_to_clipboard(ClipboardItem::new_string(text));
              }),
          ),
      )
      .child(match editor {
        Some(editor) => Textarea::new(&editor).w_full().into_any_element(),
        None => div()
          .p_2()
          .rounded(cx.theme().radius)
          .bg(cx.theme().muted)
          .text_xs()
          .font_family(cx.theme().mono_font_family.clone())
          .whitespace_normal()
          .child(if revealed { entry.value.clone() } else { MASK.into() })
          .into_any_element(),
      })
  }
}

impl Render for DataPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let Some(entries) = &self.entries else {
      return match &self.error {
        Some(err) => message(
          gpui_kit::component::IconName::CircleX,
          "Couldn't load data",
          err.clone(),
          cx,
        ),
        None => div().size_full().child(render_loading("data", cx)),
      };
    };
    if entries.is_empty() {
      return message(
        Icon::new(AppIcon::Settings),
        "No data",
        "Add keys by editing the YAML.",
        cx,
      );
    }
    let rows: Vec<_> = entries
      .iter()
      .map(|entry| self.render_entry(entry, cx).into_any_element())
      .collect();
    let dirty = self.is_dirty(cx);
    v_flex()
      .size_full()
      .when(!self.is_secret(), |el| {
        el.child(
          h_flex()
            .flex_shrink_0()
            .justify_end()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
              Button::new("data-discard")
                .label("Discard changes")
                .ghost()
                .small()
                .disabled(!dirty || self.saving)
                .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
            )
            .child(
              Button::new("data-save")
                .label("Save")
                .primary()
                .small()
                .loading(self.saving)
                .disabled(!dirty || self.saving)
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            ),
        )
      })
      .child(
        div()
          .flex_1()
          .min_h_0()
          .child(pane_scroll("data", v_flex().gap_4().children(rows))),
      )
  }
}
