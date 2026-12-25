//! Dialogs that ask for a few values before acting.

use gpui_kit::component::{
  WindowExt,
  button::{Button, ButtonVariants},
  dialog::DialogFooter,
  input::{Input, InputState},
  v_flex,
};
use gpui_kit::{App, Entity, SharedString, Window, prelude::*, px};

use crate::ui::components::form_field;

pub struct Field {
  label: &'static str,
  hint: Option<&'static str>,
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

  #[must_use]
  pub fn hint(mut self, hint: &'static str) -> Self {
    self.hint = Some(hint);
    self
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
  let title = title.into();
  let submit = std::rc::Rc::new(submit);
  let fields = std::rc::Rc::new(fields);
  if let Some(first) = fields.first() {
    first.input.update(cx, |input, cx| input.focus(window, cx));
  }
  window.open_dialog(cx, move |dialog, _, cx| {
    let form = fields.iter().fold(v_flex().gap_4(), |form, field| {
      form.child(form_field(
        field.label,
        Input::new(&field.input).w_full(),
        field.hint,
        cx,
      ))
    });
    let (fields, submit) = (fields.clone(), submit.clone());
    dialog.title(title.clone()).w(px(480.)).child(form).footer(
      DialogFooter::new()
        .child(
          Button::new("cancel")
            .label("Cancel")
            .outline()
            .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(
          Button::new("confirm")
            .label(confirm)
            .primary()
            .on_click(move |_, window, cx| {
              let values: Vec<String> = fields
                .iter()
                .map(|field| field.input.read(cx).value().trim().to_string())
                .collect();
              if values.first().is_some_and(|value| !value.is_empty()) {
                window.close_dialog(cx);
                submit(values, window, cx);
              }
            }),
        ),
    )
  });
}
