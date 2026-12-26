//! Dialogs that ask for a few values before acting.

use gpui_kit::component::{WindowExt, input::InputState, v_flex};
use gpui_kit::{App, Context, Entity, Render, SharedString, Window, prelude::*};

use super::shell::DialogShell;
use crate::ui::components::text_field;

pub struct Field {
  label: &'static str,
  hint: Option<SharedString>,
  input: Entity<InputState>,
}

impl Field {
  pub fn new(label: &'static str, value: &str, window: &mut Window, cx: &mut App) -> Self {
    let value = value.to_string();
    Self {
      label,
      hint: None,
      input: cx.new(|cx| InputState::new(window, cx).default_value(value)),
    }
  }

  /// What an empty field stands for.
  #[must_use]
  pub fn placeholder(self, placeholder: &'static str, window: &mut Window, cx: &mut App) -> Self {
    self
      .input
      .update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
    self
  }

  #[must_use]
  pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
    self.hint = Some(hint.into());
    self
  }
}

struct Fields(Vec<Field>);

impl Fields {
  fn values(&self, cx: &App) -> Vec<String> {
    let value = |field: &Field| field.input.read(cx).value().trim().to_string();
    self.0.iter().map(value).collect()
  }
}

impl Render for Fields {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    self.0.iter().fold(v_flex().gap_4(), |form, field| {
      form.child(text_field(field.label, &field.input, field.hint.as_deref(), cx))
    })
  }
}

/// Ask for the fields and pass on their values. Nothing happens while the
/// first, which is always needed, is empty.
pub fn ask(
  title: impl Into<SharedString>,
  confirm: &'static str,
  fields: Vec<Field>,
  submit: impl Fn(Vec<String>, &mut Window, &mut App) + 'static,
  window: &mut Window,
  cx: &mut App,
) {
  let submit = move |values: Vec<String>, window: &mut Window, cx: &mut App| {
    let is_filled_in = values.first().is_some_and(|value| !value.is_empty());
    if is_filled_in {
      window.close_dialog(cx);
      submit(values, window, cx);
    }
  };
  open(title.into(), confirm, fields, submit, window, cx);
}

/// Like [`ask`], when leaving everything empty is an answer too.
pub fn ask_optional(
  title: impl Into<SharedString>,
  confirm: &'static str,
  fields: Vec<Field>,
  submit: impl Fn(Vec<String>, &mut Window, &mut App) + 'static,
  window: &mut Window,
  cx: &mut App,
) {
  let submit = move |values: Vec<String>, window: &mut Window, cx: &mut App| {
    window.close_dialog(cx);
    submit(values, window, cx);
  };
  open(title.into(), confirm, fields, submit, window, cx);
}

fn open(
  title: SharedString,
  confirm: &'static str,
  fields: Vec<Field>,
  submit: impl Fn(Vec<String>, &mut Window, &mut App) + 'static,
  window: &mut Window,
  cx: &mut App,
) {
  if let Some(first) = fields.first() {
    first.input.update(cx, |input, cx| input.focus(window, cx));
  }
  let form = cx.new(|_| Fields(fields));
  let filled_in = form.clone();
  DialogShell::new(title)
    .width(480.)
    .confirm(confirm, move |window, cx| {
      submit(filled_in.read(cx).values(cx), window, cx);
    })
    .enter_confirms()
    .show(form, window, cx);
}
