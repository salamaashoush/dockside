use dockside_core::models::{ModelInfo, ModelRunner, RunnerKind};
use gpui_kit::component::{
  ActiveTheme, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{App, ClipboardItem, Context, Div, IntoElement, Render, Window, div, prelude::*};

use crate::assets::AppIcon;
use crate::services;
use crate::ui::resource::{Pane, message, pane_scroll, section_title};

/// How to use a model from other programs.
pub(super) struct ApiPane {
  runner: RunnerKind,
  model: String,
}

impl ApiPane {
  pub fn open(model: &ModelInfo, cx: &mut App) -> Pane {
    let pane = Self {
      runner: model.runner,
      model: model.name.clone(),
    };
    Pane::new(cx.new(|_| pane))
  }
}

/// Where containers reach the runner. The engine's own address on its default
/// network works from every one of them.
fn container_address(runner: &ModelRunner, cx: &App) -> Option<String> {
  let networks = &crate::state::docker_state(cx).read(cx).networks;
  let bridge = networks.iter().find(|network| network.name == "bridge")?;
  let gateway = bridge.ipam.as_ref()?.config.first()?.gateway.clone()?;
  let port = runner.address.rsplit(':').next()?;
  (runner.kind == RunnerKind::Docker).then(|| format!("http://{gateway}:{port}/engines/v1"))
}

fn curl(address: &str, model: &str) -> String {
  format!(
    "curl {address}/chat/completions \\\n  -H 'Content-Type: application/json' \\\n  \
     -d '{{\"model\": \"{model}\", \"messages\": [{{\"role\": \"user\", \"content\": \"Hello\"}}]}}'"
  )
}

fn python(address: &str, model: &str) -> String {
  format!(
    "from openai import OpenAI\n\n\
     client = OpenAI(base_url=\"{address}\", api_key=\"unused\")\n\
     answer = client.chat.completions.create(\n    \
     model=\"{model}\",\n    \
     messages=[{{\"role\": \"user\", \"content\": \"Hello\"}}],\n\
     )\n\
     print(answer.choices[0].message.content)"
  )
}

fn snippet(title: &'static str, text: String, cx: &App) -> Div {
  let theme = cx.theme();
  let copied = text.clone();
  v_flex()
    .gap_2()
    .child(
      h_flex().justify_between().child(section_title(title)).child(
        Button::new(title)
          .icon(AppIcon::Copy)
          .ghost()
          .xsmall()
          .tooltip("Copy")
          .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
      ),
    )
    .child(
      div()
        .p_3()
        .rounded(theme.radius)
        .bg(theme.secondary)
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .whitespace_normal()
        .child(text),
    )
}

impl Render for ApiPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let Some(runner) = services::model_runner(self.runner, cx) else {
      return message(
        AppIcon::Network,
        "Not running",
        format!("{} has to run to be used from other programs.", self.runner.name()),
        cx,
      );
    };
    let address = runner.openai_address();
    let inside = container_address(&runner, cx);
    div().size_full().child(pane_scroll(
      "api",
      v_flex()
        .gap_6()
        .child(div().text_sm().text_color(cx.theme().muted_foreground).child(
          "Programs made for the API of OpenAI can use this model. Give them this address, and any text as the key.",
        ))
        .child(snippet("Address", address.clone(), cx))
        .children(inside.map(|inside| snippet("Address from containers", inside, cx)))
        .child(snippet("Try it", curl(&address, &self.model), cx))
        .child(snippet("Python", python(&address, &self.model), cx)),
    ))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_command_carries_valid_json() {
    let command = curl("http://127.0.0.1:12434/engines/v1", "ai/example");
    let body = command.split('\'').nth(3).unwrap();
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["model"], "ai/example");
  }
}
