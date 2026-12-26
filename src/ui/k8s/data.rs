//! Reads and changes the keys of a config map or secret.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use dockside_core::docker::format_bytes;
use dockside_core::kubernetes::{DataChanges, DataValue, K8sKind, ObjectData, check_key, describe_certificate};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{
  ActiveTheme, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  AnyElement, App, Context, Div, Entity, KeyDownEvent, PathPromptOptions, Render, SharedString, Stateful, Subscription,
  Task, Window, div, prelude::*, rems,
};

use crate::assets::AppIcon;
use crate::services;
use crate::state::ObjectRef;
use crate::ui::components::{Tone, code_editor, guess_language, render_loading};
use crate::ui::prompt::{Field, ask};
use crate::ui::resource::{Pane, message, pane_toolbar};

/// A certificate that ends sooner is worth a warning.
const SOON: i64 = 30 * 24 * 3600;
/// Larger files don't fit into an object.
const LARGEST: u64 = 1 << 20;

pub(super) struct DataPane {
  object: ObjectRef,
  /// As the cluster has it.
  data: Option<Result<ObjectData, SharedString>>,
  changes: DataChanges,
  selected: Option<String>,
  /// Of the texts looked at so far.
  editors: HashMap<String, (Entity<EditorState>, Subscription)>,
  revealed: HashSet<String>,
  is_saving: bool,
  work: Task<()>,
}

impl DataPane {
  pub fn open(object: ObjectRef, window: &mut Window, cx: &mut App) -> Pane {
    let view = cx.new(|cx| {
      let mut pane = Self {
        object,
        data: None,
        changes: DataChanges::new(),
        selected: None,
        editors: HashMap::new(),
        revealed: HashSet::new(),
        is_saving: false,
        work: Task::ready(()),
      };
      pane.reload(window, cx);
      pane
    });
    let dirty = view.clone();
    Pane::new(view).dirty_when(move |cx| !dirty.read(cx).changes.is_empty())
  }

  fn is_secret(&self) -> bool {
    self.object.kind == K8sKind::Secret
  }

  fn saved(&self) -> Option<&ObjectData> {
    self.data.as_ref()?.as_ref().ok()
  }

  fn is_immutable(&self) -> bool {
    self.saved().is_some_and(|data| data.is_immutable)
  }

  /// Read everything again, without the changes made here.
  fn reload(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let data = services::object_data(&self.object, cx);
    self.work = cx.spawn_in(window, async move |this, cx| {
      let data = data.await.map_err(|err| format!("{err:#}").into());
      this
        .update_in(cx, |this, window, cx| {
          this.data = Some(data);
          this.is_saving = false;
          this.changes.clear();
          this.editors.clear();
          let keys = this.keys();
          let selected = this.selected.take().filter(|key| keys.contains(key));
          if let Some(key) = selected.or_else(|| keys.first().cloned()) {
            this.select(key, window, cx);
          }
          cx.notify();
        })
        .ok();
    });
    cx.notify();
  }

  /// Every key, including those that are new or about to go.
  fn keys(&self) -> Vec<String> {
    let saved = self.saved().into_iter().flat_map(|data| data.entries.keys());
    let mut keys: Vec<String> = saved.chain(self.changes.keys()).cloned().collect();
    keys.sort();
    keys.dedup();
    keys
  }

  fn saved_value(&self, key: &str) -> Option<&DataValue> {
    self.saved()?.entries.get(key)
  }

  fn is_removed(&self, key: &str) -> bool {
    self.changes.get(key).is_some_and(Option::is_none)
  }

  /// What a key has now. One that is about to go still has what it had.
  fn value(&self, key: &str) -> Option<&DataValue> {
    let changed = self.changes.get(key).and_then(Option::as_ref);
    changed.or_else(|| self.saved_value(key))
  }

  fn select(&mut self, key: String, window: &mut Window, cx: &mut Context<'_, Self>) {
    if let Some(DataValue::Text(text)) = self.value(&key)
      && !self.editors.contains_key(&key)
    {
      let text = text.clone();
      let language = guess_language(&key, &text);
      let editor = cx.new(|cx| {
        code_editor(language, window, cx)
          .line_number(true)
          .searchable(true)
          .soft_wrap(true)
          .default_value(text)
      });
      let edited = key.clone();
      let edits = cx.subscribe(&editor, move |this, editor, event, cx| {
        if matches!(event, InputEvent::Change) {
          let text = editor.read(cx).value().to_string();
          this.set(&edited, DataValue::Text(text), cx);
        }
      });
      self.editors.insert(key.clone(), (editor, edits));
    }
    self.selected = Some(key);
    cx.notify();
  }

  fn set(&mut self, key: &str, value: DataValue, cx: &mut Context<'_, Self>) {
    if self.saved_value(key) == Some(&value) {
      self.changes.remove(key);
    } else {
      self.changes.insert(key.to_string(), Some(value));
    }
    cx.notify();
  }

  fn remove(&mut self, key: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
    if self.saved_value(key).is_some() {
      self.changes.insert(key.to_string(), None);
    } else {
      self.changes.remove(key);
      self.selected = None;
      if let Some(first) = self.keys().first().cloned() {
        self.select(first, window, cx);
      }
    }
    self.editors.remove(key);
    cx.notify();
  }

  /// Take back every change to a key.
  fn restore(&mut self, key: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.changes.remove(key);
    self.editors.remove(key);
    self.select(key.to_string(), window, cx);
  }

  fn save(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let Some(data) = self
      .saved()
      .cloned()
      .filter(|_| !self.changes.is_empty() && !self.is_saving)
    else {
      return;
    };
    self.is_saving = true;
    let (view, handle) = (cx.weak_entity(), window.window_handle());
    services::change_object_data(&self.object, self.changes.clone(), data, cx, move |is_saved, cx| {
      handle
        .update(cx, |_, window, cx| {
          view.update(cx, |this, cx| {
            this.is_saving = false;
            if is_saved {
              this.reload(window, cx);
            }
            cx.notify();
          })
        })
        .ok();
    });
    cx.notify();
  }

  fn ask_key(renamed: Option<String>, window: &mut Window, cx: &mut Context<'_, Self>) {
    let (title, action, name) = match &renamed {
      Some(key) => (format!("Rename {key}"), "Rename", key.clone()),
      None => ("Add a key".into(), "Add", String::new()),
    };
    let fields = vec![Field::new("Key", &name, window, cx).hint("Often the name of a file, such as app.yaml.")];
    let view = cx.weak_entity();
    let submit = move |mut values: Vec<String>, window: &mut Window, cx: &mut App| {
      let key = values.remove(0);
      let result = view.update(cx, |this, cx| {
        check_key(&key)?;
        let is_taken = this.value(&key).is_some() && !this.is_removed(&key);
        if is_taken {
          return Err(format!("There already is a key named {key}"));
        }
        let value = renamed.as_ref().and_then(|old| this.value(old).cloned());
        this.editors.remove(&key);
        this.set(&key, value.unwrap_or_else(|| DataValue::Text(String::new())), cx);
        this.revealed.insert(key.clone());
        if let Some(old) = &renamed {
          this.remove(old, window, cx);
        }
        this.select(key, window, cx);
        Ok(())
      });
      if let Ok(Err(problem)) = result {
        services::report_failure(problem, cx);
      }
    };
    ask(title, action, fields, submit, window, cx);
  }

  fn ask_file(&mut self, key: String, window: &mut Window, cx: &mut Context<'_, Self>) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
      files: true,
      directories: false,
      multiple: false,
      prompt: Some("Use".into()),
    });
    self.work = cx.spawn_in(window, async move |this, cx| {
      let Ok(Ok(Some(files))) = chosen.await else { return };
      let Some(file) = files.into_iter().next() else { return };
      let read = cx.background_executor().spawn(async move { read_file(&file) }).await;
      this
        .update_in(cx, |this, window, cx| match read {
          Ok(bytes) => {
            this.editors.remove(&key);
            this.set(&key, DataValue::from_bytes(bytes), cx);
            this.select(key, window, cx);
          }
          Err(err) => services::report_failure(format!("Couldn't use the file: {err:#}"), cx),
        })
        .ok();
    });
  }

  fn save_file(&self, key: &str, cx: &mut Context<'_, Self>) {
    let Some(bytes) = self.value(key).map(|value| value.bytes().to_vec()) else {
      return;
    };
    let folder = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&folder, Some(key));
    cx.spawn(async move |_, cx| {
      let Ok(Ok(Some(path))) = chosen.await else { return };
      let name = path.display().to_string();
      let written = cx
        .background_executor()
        .spawn(async move { std::fs::write(path, bytes) });
      let written = written.await;
      cx.update(|cx| match written {
        Ok(()) => services::report_success(format!("Saved {name}"), cx),
        Err(err) => services::report_failure(format!("Couldn't save {name}: {err}"), cx),
      });
    })
    .detach();
  }

  fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
    let mods = event.keystroke.modifiers;
    if event.keystroke.key == "s" && mods.secondary(cx) && !mods.shift {
      self.save(window, cx);
      cx.stop_propagation();
    }
  }

  // Drawing

  fn render_toolbar(&self, cx: &mut Context<'_, Self>) -> Div {
    let count = self.changes.len();
    let summary = if self.is_immutable() {
      "Immutable: it can only be deleted and made again".to_string()
    } else {
      match count {
        0 => String::new(),
        1 => "1 change".into(),
        count => format!("{count} changes"),
      }
    };
    pane_toolbar(cx)
      .gap_2()
      .when(!self.is_immutable(), |el| {
        el.child(
          Button::new("add-key")
            .icon(Icon::new(AppIcon::Plus))
            .label("Add key…")
            .ghost()
            .small()
            .on_click(cx.listener(|_, _, window, cx| Self::ask_key(None, window, cx))),
        )
      })
      .child(div().flex_1())
      .child(div().text_xs().text_color(cx.theme().muted_foreground).child(summary))
      .when(count > 0, |el| {
        el.child(
          Button::new("data-discard")
            .label("Discard")
            .ghost()
            .small()
            .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
        )
        .child(
          Button::new("data-save")
            .label("Save")
            .primary()
            .small()
            .loading(self.is_saving)
            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
        )
      })
      .when(count == 0, |el| {
        el.child(
          Button::new("data-reload")
            .icon(Icon::new(AppIcon::Refresh))
            .ghost()
            .small()
            .tooltip("Reload")
            .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
        )
      })
  }

  fn render_key(&self, key: &String, cx: &mut Context<'_, Self>) -> Stateful<Div> {
    let theme = cx.theme();
    let is_selected = self.selected.as_ref() == Some(key);
    let is_removed = self.is_removed(key);
    let is_changed = self.changes.contains_key(key);
    let value = self.value(key);
    let icon = match value {
      Some(DataValue::Binary(_)) => IconName::HardDrive,
      _ => IconName::File,
    };
    let size = value.map(|value| format_bytes(value.bytes().len() as u64));
    let (hover, active, muted) = (theme.list_hover, theme.list_active, theme.muted_foreground);
    let chosen = key.clone();
    h_flex()
      .id(SharedString::from(format!("key-{key}")))
      .role(gpui_kit::Role::Button)
      .aria_label(key.clone())
      .gap_2()
      .px_2()
      .py_1p5()
      .rounded(theme.radius)
      .text_sm()
      .cursor_pointer()
      .when_else(is_selected, |el| el.bg(active), |el| el.hover(move |el| el.bg(hover)))
      .child(Icon::new(icon).small().text_color(muted))
      .child(
        div()
          .flex_1()
          .min_w_0()
          .truncate()
          .when(is_removed, |el| el.line_through().text_color(muted))
          .when(is_changed && !is_removed, |el| el.text_color(theme.warning))
          .child(key.clone()),
      )
      .children(size.map(|size| div().flex_shrink_0().text_xs().text_color(muted).child(size)))
      .on_click(cx.listener(move |this, _, window, cx| this.select(chosen.clone(), window, cx)))
  }

  fn render_menu(&self, key: &str, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let (view, key) = (cx.entity(), key.to_string());
    let is_changed = self.changes.contains_key(&key) && self.saved_value(&key).is_some();
    let (is_removed, is_immutable) = (self.is_removed(&key), self.is_immutable());
    Button::new("key-options")
      .icon(IconName::Ellipsis)
      .ghost()
      .small()
      .tooltip("Options")
      .dropdown_menu(move |mut menu, _, _| {
        let item = |label: &'static str, run: fn(&mut Self, String, &mut Window, &mut Context<'_, Self>)| {
          let (view, key) = (view.clone(), key.clone());
          PopupMenuItem::new(label).on_click(move |_, window, cx| {
            view.update(cx, |this, cx| run(this, key.clone(), window, cx));
          })
        };
        menu = menu.item(item("Save as file…", |this, key, _, cx| this.save_file(&key, cx)));
        if is_immutable {
          return menu;
        }
        menu = menu.item(item("Use a file…", Self::ask_file));
        if is_changed {
          menu = menu.item(item("Undo changes", |this, key, window, cx| {
            this.restore(&key, window, cx);
          }));
        }
        if !is_removed {
          menu = menu
            .separator()
            .item(item("Rename…", |_, key, window, cx| {
              Self::ask_key(Some(key), window, cx);
            }))
            .item(item("Remove", |this, key, window, cx| this.remove(&key, window, cx)));
        }
        menu
      })
  }

  fn render_value(&self, key: &String, cx: &mut Context<'_, Self>) -> Div {
    let is_hidden = self.is_secret() && !self.revealed.contains(key);
    let value = self.value(key);
    let muted = cx.theme().muted_foreground;
    let certificate = match value {
      Some(DataValue::Text(text)) => describe_certificate(text),
      _ => None,
    };
    let certificate = certificate.map(|(name, until)| {
      let left = until.as_second() - jiff::Timestamp::now().as_second();
      let (word, tone) = match left {
        ..0 => ("expired", Tone::Danger),
        0..SOON => ("expires", Tone::Warning),
        _ => ("valid until", Tone::Neutral),
      };
      let day = dockside_core::time::format_local(until)[..10].to_string();
      div()
        .text_xs()
        .text_color(tone.color(cx))
        .child(format!("Certificate for {name}, {word} {day}"))
    });
    let copied = match value {
      Some(DataValue::Text(text)) => Some(text.clone()),
      _ => None,
    };
    let revealed = key.clone();
    let header = h_flex()
      .flex_shrink_0()
      .gap_2()
      .px_4()
      .py_2()
      .child(
        v_flex()
          .flex_1()
          .min_w_0()
          .child(div().truncate().text_sm().child(key.clone()))
          .children(certificate),
      )
      .when(self.is_secret(), |el| {
        let (icon, tooltip) = if is_hidden {
          (IconName::Eye, "Show")
        } else {
          (IconName::EyeOff, "Hide")
        };
        el.child(
          Button::new("reveal")
            .icon(icon)
            .ghost()
            .small()
            .tooltip(tooltip)
            .on_click(cx.listener(move |this, _, _, cx| {
              if !this.revealed.remove(&revealed) {
                this.revealed.insert(revealed.clone());
              }
              cx.notify();
            })),
        )
      })
      .children(copied.map(|text| Clipboard::new("copy-value").small().tooltip("Copy").value(text)))
      .child(self.render_menu(key, cx));

    let body: AnyElement = if self.is_removed(key) {
      let restored = key.clone();
      message(Icon::new(AppIcon::Trash), "Removed", "It goes once you save.", cx)
        .child(
          Button::new("restore")
            .label("Keep it")
            .outline()
            .small()
            .on_click(cx.listener(move |this, _, window, cx| this.restore(&restored, window, cx))),
        )
        .into_any_element()
    } else if is_hidden {
      let shown = key.clone();
      message(IconName::EyeOff, "Hidden", "Copying works without showing it.", cx)
        .child(
          Button::new("show-value")
            .label("Show")
            .outline()
            .small()
            .on_click(cx.listener(move |this, _, _, cx| {
              this.revealed.insert(shown.clone());
              cx.notify();
            })),
        )
        .into_any_element()
    } else if let Some((editor, _)) = self.editors.get(key) {
      Editor::new(editor)
        .size_full()
        .appearance(false)
        .readonly(self.is_immutable())
        .aria_label(key.clone())
        .into_any_element()
    } else {
      message(
        IconName::HardDrive,
        "Not text",
        "Save it as a file to open it with something else.",
        cx,
      )
      .into_any_element()
    };
    v_flex().flex_1().min_w_0().h_full().child(header).child(
      div()
        .flex_1()
        .min_h_0()
        .border_t_1()
        .border_color(cx.theme().border)
        .text_color(if is_hidden { muted } else { cx.theme().foreground })
        .child(body),
    )
  }
}

fn read_file(path: &PathBuf) -> anyhow::Result<Vec<u8>> {
  let size = std::fs::metadata(path)?.len();
  anyhow::ensure!(
    size < LARGEST,
    "it is {}, and 1 MiB is the most there is room for",
    format_bytes(size)
  );
  Ok(std::fs::read(path)?)
}

impl Render for DataPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let body: AnyElement = match &self.data {
      None => render_loading("data", cx).into_any_element(),
      Some(Err(why)) => message(IconName::CircleX, "Couldn't load the data", why.clone(), cx).into_any_element(),
      Some(Ok(_)) => {
        let keys = self.keys();
        match self.selected.clone().filter(|key| keys.contains(key)) {
          None => message(
            Icon::new(AppIcon::Config),
            "No keys",
            "Add one to put something in it.",
            cx,
          )
          .into_any_element(),
          Some(selected) => {
            // One key needs no choosing.
            let list = (keys.len() > 1).then(|| {
              div()
                .id("keys")
                .w(rems(13.))
                .flex_shrink_0()
                .h_full()
                .border_r_1()
                .border_color(cx.theme().border)
                .overflow_y_scrollbar()
                .child(
                  v_flex()
                    .p_2()
                    .gap_0p5()
                    .children(keys.iter().map(|key| self.render_key(key, cx))),
                )
            });
            h_flex()
              .size_full()
              .items_start()
              .children(list)
              .child(self.render_value(&selected, cx))
              .into_any_element()
          }
        }
      }
    };
    v_flex()
      .size_full()
      .on_key_down(cx.listener(Self::on_key))
      .child(self.render_toolbar(cx))
      .child(div().flex_1().min_h_0().child(body))
  }
}
