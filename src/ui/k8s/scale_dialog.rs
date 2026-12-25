use gpui_kit::component::WindowExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::input::{InputState, NumberInput, NumberInputEvent, StepAction};
use gpui_kit::{App, Context, Entity, Render, Subscription, Window, prelude::*, rems};

use crate::services;
use crate::state::ObjectRef;

/// Asks how many copies of a workload to run.
struct ScaleForm {
  current: i32,
  replicas: Entity<InputState>,
  _steps: Subscription,
}

impl ScaleForm {
  fn new(current: i32, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let replicas = cx.new(|cx| InputState::new(window, cx).default_value(current.to_string()));
    Self {
      current,
      _steps: cx.subscribe_in(
        &replicas,
        window,
        |this, input, event: &NumberInputEvent, window, cx| {
          let NumberInputEvent::Step(step) = event;
          let next = match step {
            StepAction::Increment => this.value(cx).unwrap_or(0) + 1,
            StepAction::Decrement => (this.value(cx).unwrap_or(0) - 1).max(0),
          };
          input.update(cx, |input, cx| input.set_value(next.to_string(), window, cx));
        },
      ),
      replicas,
    }
  }

  fn value(&self, cx: &App) -> Option<i32> {
    let value: i32 = self.replicas.read(cx).value().trim().parse().ok()?;
    (0..=1000).contains(&value).then_some(value)
  }
}

impl Render for ScaleForm {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let note = match self.value(cx) {
      Some(0) => "Stops every pod. The workload stays and can be scaled up again.".to_string(),
      Some(_) => format!("Currently {}.", self.current),
      None => "Enter a number from 0 to 1000.".to_string(),
    };
    Form::new().child(
      Field::new()
        .label("Replicas")
        .child(NumberInput::new(&self.replicas))
        .description(note),
    )
  }
}

pub fn open_scale_dialog(object: ObjectRef, current: i32, window: &mut Window, cx: &mut App) {
  let form = cx.new(|cx| ScaleForm::new(current, window, cx));
  window.open_dialog(cx, move |dialog, window, _| {
    let (form_ref, target) = (form.clone(), object.clone());
    let scale = move |window: &mut Window, cx: &mut App| {
      if let Some(replicas) = form_ref.read(cx).value(cx) {
        services::scale_workload(&target, replicas, cx);
        window.close_dialog(cx);
      }
    };
    let on_enter = scale.clone();
    dialog
      .title(format!("Scale {}", object.name))
      .width(rems(24.).to_pixels(window.rem_size()))
      .child(form.clone())
      .on_ok(move |_, window, cx| {
        on_enter(window, cx);
        false
      })
      .footer(
        DialogFooter::new()
          .child(
            Button::new("cancel")
              .label("Cancel")
              .on_click(|_, window, cx| window.close_dialog(cx)),
          )
          .child(
            Button::new("scale")
              .label("Scale")
              .primary()
              .on_click(move |_, window, cx| scale(window, cx)),
          ),
      )
  });
}
