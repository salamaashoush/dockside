use dockside_core::docker::RegistrySearchResult;
use dockside_core::models::RunnerKind;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::{App, Context, Entity, Render, Subscription, Task, Window, div, prelude::*, rems};

use crate::services;
use crate::state::docker_state;
use crate::ui::components::{choice_field, form_field, render_loading, text_field};
use crate::ui::shell::DialogShell;

/// Choose a model by name, or from what Docker publishes.
struct GetModel {
  runners: Vec<RunnerKind>,
  runner: usize,
  name: Entity<InputState>,
  catalog: Option<Result<Vec<RegistrySearchResult>, String>>,
  _load: Task<()>,
  _typed: Subscription,
}

impl GetModel {
  fn new(runners: Vec<RunnerKind>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let name = cx.new(|cx| InputState::new(window, cx).placeholder("ai/smollm2"));
    // The dialog takes the focus when it opens.
    let first = name.clone();
    window.defer(cx, move |window, cx| {
      first.update(cx, |input, cx| input.focus(window, cx));
    });
    let catalog = services::list_model_catalog(cx);
    Self {
      runners,
      runner: 0,
      catalog: None,
      _load: cx.spawn(async move |this, cx| {
        let catalog = catalog.await.map_err(|err| format!("{err:#}"));
        this
          .update(cx, |this, cx| {
            this.catalog = Some(catalog);
            cx.notify();
          })
          .ok();
      }),
      _typed: cx.subscribe(&name, |_, _, event, cx| {
        if matches!(event, InputEvent::Change) {
          cx.notify();
        }
      }),
      name,
    }
  }

  fn chosen(&self, cx: &App) -> Option<(RunnerKind, String)> {
    let name = self.name.read(cx).value().trim().to_string();
    let runner = self.runners.get(self.runner).copied()?;
    (!name.is_empty()).then_some((runner, name))
  }

  fn render_catalog(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let models = match &self.catalog {
      None => return render_loading("models", cx).into_any_element(),
      Some(Err(problem)) => {
        return div()
          .p_3()
          .text_sm()
          .text_color(cx.theme().muted_foreground)
          .child(format!("The list isn't available, but names still work. {problem}"))
          .into_any_element();
      }
      Some(Ok(models)) => models,
    };
    let typed = self.name.read(cx).value().trim().to_lowercase();
    // The catalog has names, not tags.
    let typed = typed.split(':').next().unwrap_or_default();
    // One that was picked is not a search.
    let is_picked = models.iter().any(|model| model.name == typed);
    let matches = models.iter().filter(|model| is_picked || model.name.contains(typed));
    let theme = cx.theme();
    let (muted, hover, active, border) = (
      theme.muted_foreground,
      theme.list_hover,
      theme.list_active,
      theme.border,
    );
    let mut rows = Vec::new();
    for (ix, model) in matches.enumerate() {
      let name = model.name.clone();
      let description = model.description.clone();
      rows.push(
        v_flex()
          .id(("catalog", ix))
          .role(gpui_kit::Role::Button)
          .aria_label(name.clone())
          .px_3()
          .py_2()
          .border_b_1()
          .border_color(border)
          .cursor_pointer()
          .hover(move |el| el.bg(hover))
          .when(model.name == typed, |el| el.bg(active))
          .child(
            h_flex().justify_between().text_sm().child(name.clone()).child(
              div()
                .text_xs()
                .text_color(muted)
                .child(format!("{} stars", model.stars)),
            ),
          )
          .when(!description.is_empty(), |el| {
            el.child(div().text_xs().text_color(muted).truncate().child(description))
          })
          .on_click(cx.listener(move |this, _, window, cx| {
            let name = name.clone();
            this.name.update(cx, |input, cx| input.set_value(name, window, cx));
            cx.notify();
          })),
      );
    }
    if rows.is_empty() {
      return div()
        .p_3()
        .text_sm()
        .text_color(muted)
        .child("Docker publishes none with this name. Models from elsewhere work too, by their full name.")
        .into_any_element();
    }
    div()
      .size_full()
      .overflow_y_scrollbar()
      .child(v_flex().children(rows))
      .into_any_element()
  }
}

impl Render for GetModel {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let is_docker = self.runners.get(self.runner) == Some(&RunnerKind::Docker);
    let hint = if is_docker {
      "Add a tag for another size, as in ai/qwen3:0.6B-Q4_K_M. Hugging Face models start with hf.co/."
    } else {
      "As listed on ollama.com/library, such as llama3.2."
    };
    let labels: Vec<&'static str> = self.runners.iter().map(|runner| runner.name()).collect();
    let form = cx.weak_entity();
    let theme = cx.theme();
    let (border, radius) = (theme.border, theme.radius);
    v_flex()
      .gap_4()
      .when(labels.len() > 1, |el| {
        el.child(choice_field(
          "Run it in",
          &labels,
          self.runner,
          None,
          cx,
          move |ix, _, cx| {
            form
              .update(cx, |form, cx| {
                form.runner = ix;
                cx.notify();
              })
              .ok();
          },
        ))
      })
      .child(text_field("Model", &self.name, Some(hint), cx))
      .when(is_docker, |el| {
        let catalog = div()
          .h(rems(18.))
          .border_1()
          .border_color(border)
          .rounded(radius)
          .overflow_hidden()
          .child(self.render_catalog(cx));
        el.child(form_field("Published by Docker", catalog, None, cx))
      })
  }
}

struct Explanation;

impl Render for Explanation {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    div()
      .text_sm()
      .text_color(cx.theme().muted_foreground)
      .child("Models run in a container of Docker's model runner. Setting it up downloads about 1 GB.")
  }
}

pub fn open_get_model_dialog(window: &mut Window, cx: &mut App) {
  let runners: Vec<RunnerKind> = docker_state(cx)
    .read(cx)
    .model_runners
    .iter()
    .map(|runner| runner.kind)
    .collect();
  if runners.is_empty() {
    let explanation = cx.new(|_| Explanation);
    DialogShell::new("Set up the model runner first?")
      .width(480.)
      .confirm("Set up", |window, cx| {
        window.close_dialog(cx);
        services::set_up_model_runner(cx);
      })
      .enter_confirms()
      .show(explanation, window, cx);
    return;
  }
  let form = cx.new(|cx| GetModel::new(runners, window, cx));
  let filled_in = form.clone();
  DialogShell::new("Get model")
    .width(600.)
    .confirm("Get", move |window, cx| {
      if let Some((runner, name)) = filled_in.read(cx).chosen(cx) {
        window.close_dialog(cx);
        services::pull_model(runner, &name, cx);
      }
    })
    .enter_confirms()
    .show(form, window, cx);
}
