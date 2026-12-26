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
  let first = fields.first().map(|field| field.input.clone());
  let form = cx.new(|_| Fields(fields));
  let filled_in = form.clone();
  DialogShell::new(title)
    .width(480.)
    .confirm(confirm, move |window, cx| {
      submit(filled_in.read(cx).values(cx), window, cx);
    })
    .enter_confirms()
    .show(form, window, cx);
  // Only once the dialog knows what had the focus, to give it back later.
  if let Some(first) = first {
    window.defer(cx, move |window, cx| {
      first.update(cx, |input, cx| input.focus(window, cx));
    });
  }
}

#[cfg(test)]
mod tests {
  use gpui_kit::component::Root;
  use gpui_kit::{FocusHandle, TestAppContext, div};

  use super::*;

  struct Page(FocusHandle);

  impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
      div().size_full().track_focus(&self.0)
    }
  }

  /// Otherwise the next key is about something else than what is in view.
  #[gpui_kit::test]
  fn what_had_the_focus_gets_it_back(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|window, cx| {
      let page = cx.new(|cx| Page(cx.focus_handle()));
      Root::new(page, window, cx)
    });
    let page = cx.update(|window, cx| {
      let page = Root::read(window, cx).view().clone().downcast::<Page>().unwrap();
      page.read(cx).0.clone()
    });
    cx.update(|window, cx| page.focus(window, cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
      let fields = vec![Field::new("Name", "old", window, cx)];
      ask("Rename", "Rename", fields, |_, _, _| {}, window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, _| assert!(!page.is_focused(window)));
    cx.update(WindowExt::close_dialog);
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|window, _| assert!(page.is_focused(window)));
  }
}
