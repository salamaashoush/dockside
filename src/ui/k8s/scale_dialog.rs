use gpui_kit::component::WindowExt;
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::input::{InputState, NumberInput, NumberInputEvent, StepAction};
use gpui_kit::{App, Context, Entity, Render, Subscription, Window, prelude::*};

use crate::services;
use crate::state::ObjectRef;
use crate::ui::shell::DialogShell;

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
  let (filled_in, title) = (form.clone(), format!("Scale {}", object.name));
  DialogShell::new(title)
    .width(400.)
    .confirm("Scale", move |window, cx| {
      if let Some(replicas) = filled_in.read(cx).value(cx) {
        window.close_dialog(cx);
        services::scale_workload(&object, replicas, cx);
      }
    })
    .enter_confirms()
    .show(form, window, cx);
}
