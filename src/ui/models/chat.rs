use std::collections::HashMap;
use std::time::{Duration, Instant};

use dockside_core::models::{ChatMessage, ChatPart, ChatRole, ModelInfo, RunnerKind};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{
  ActiveTheme, Disableable, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  App, ClipboardItem, Context, Div, Entity, Global, Render, ScrollHandle, SharedString, Subscription, Task, Window,
  div, prelude::*, px, rems,
};

use crate::assets::AppIcon;
use crate::services;
use crate::ui::resource::{Pane, message};

/// Often enough to look continuous, without drawing every single token.
const REDRAW: Duration = Duration::from_millis(40);

#[derive(Default)]
struct Answer {
  thought: String,
  text: String,
  problem: Option<String>,
  /// Parts so far. Both servers send one for each token.
  parts: u32,
  first_part: Option<Instant>,
  took: Option<Duration>,
}

impl Answer {
  fn add(&mut self, at: Instant, part: anyhow::Result<ChatPart>) {
    let first = *self.first_part.get_or_insert(at);
    self.parts += 1;
    self.took = Some(at.duration_since(first));
    match part {
      Ok(ChatPart::Thought(thought)) => self.thought.push_str(&thought),
      Ok(ChatPart::Text(text)) => self.text.push_str(&text),
      Err(err) => self.problem = Some(format!("{err:#}")),
    }
  }

  fn speed(&self) -> Option<f64> {
    let seconds = self.took?.as_secs_f64();
    // The first one starts the clock.
    (self.parts > 5 && seconds > 0.).then(|| f64::from(self.parts - 1) / seconds)
  }
}

struct Exchange {
  question: String,
  answer: Answer,
}

/// A conversation, which goes on while another page is open.
struct Chat {
  runner: RunnerKind,
  model: String,
  exchanges: Vec<Exchange>,
  answering: Option<Task<()>>,
}

impl Chat {
  fn ask(&mut self, question: String, cx: &mut Context<'_, Self>) {
    let mut messages = self.history();
    messages.push(ChatMessage {
      role: ChatRole::User,
      content: question.clone(),
    });
    let mut answer = Answer::default();
    let Some(runner) = services::model_runner(self.runner, cx) else {
      answer.problem = Some(format!("{} doesn't answer. Is it running?", self.runner.name()));
      self.exchanges.push(Exchange { question, answer });
      cx.notify();
      return;
    };
    self.exchanges.push(Exchange { question, answer });
    let mut parts = services::ask_model(runner, self.model.clone(), messages, cx);
    self.answering = Some(cx.spawn(async move |this, cx| {
      while let Some(part) = parts.recv().await {
        let mut arrived = vec![part];
        while let Ok(part) = parts.try_recv() {
          arrived.push(part);
        }
        let shown = this.update(cx, |this, cx| {
          if let Some(exchange) = this.exchanges.last_mut() {
            for (at, part) in arrived {
              exchange.answer.add(at, part);
            }
          }
          cx.notify();
        });
        if shown.is_err() {
          return;
        }
        cx.background_executor().timer(REDRAW).await;
      }
      this
        .update(cx, |this, cx| {
          this.answering = None;
          // It is in memory now.
          services::refresh_models(cx);
          cx.notify();
        })
        .ok();
    }));
    cx.notify();
  }

  fn history(&self) -> Vec<ChatMessage> {
    let answered = self
      .exchanges
      .iter()
      .filter(|exchange| !exchange.answer.text.is_empty());
    answered
      .flat_map(|exchange| {
        [
          ChatMessage {
            role: ChatRole::User,
            content: exchange.question.clone(),
          },
          ChatMessage {
            role: ChatRole::Assistant,
            content: exchange.answer.text.clone(),
          },
        ]
      })
      .collect()
  }

  fn stop(&mut self, cx: &mut Context<'_, Self>) {
    self.answering = None;
    cx.notify();
  }

  fn clear(&mut self, cx: &mut Context<'_, Self>) {
    self.answering = None;
    self.exchanges.clear();
    cx.notify();
  }
}

/// Conversations by model, for as long as the app runs.
#[derive(Default)]
struct Chats(HashMap<(RunnerKind, String), Entity<Chat>>);

impl Global for Chats {}

pub(super) struct ChatPane {
  chat: Entity<Chat>,
  question: Entity<TextareaState>,
  scroll: ScrollHandle,
  _subscriptions: [Subscription; 2],
}

impl ChatPane {
  pub fn open(model: &ModelInfo, window: &mut Window, cx: &mut App) -> Pane {
    let key = (model.runner, model.name.clone());
    let known = cx.default_global::<Chats>().0.get(&key).cloned();
    let chat = known.unwrap_or_else(|| {
      let chat = cx.new(|_| Chat {
        runner: model.runner,
        model: model.name.clone(),
        exchanges: Vec::new(),
        answering: None,
      });
      cx.global_mut::<Chats>().0.insert(key, chat.clone());
      chat
    });
    Pane::new(cx.new(|cx| {
      let question = cx.new(|cx| {
        TextareaState::new(window, cx)
          .auto_grow(1, 8)
          .submit_on_enter(true)
          .placeholder("Ask something")
      });
      let on_question = cx.subscribe_in(&question, window, |this: &mut Self, _, event, window, cx| {
        if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
          this.send(window, cx);
        }
      });
      let on_answer = cx.observe(&chat, |this, _, cx| {
        // Follow the answer, unless the user is reading further up.
        let below = this.scroll.max_offset().y + this.scroll.offset().y;
        if below < px(80.) {
          this.scroll.scroll_to_bottom();
        }
        cx.notify();
      });
      let scroll = ScrollHandle::new();
      scroll.scroll_to_bottom();
      Self {
        chat,
        question,
        scroll,
        _subscriptions: [on_question, on_answer],
      }
    }))
  }

  fn send(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    let question = self.question.read(cx).value().trim().to_string();
    if question.is_empty() || self.chat.read(cx).answering.is_some() {
      return;
    }
    self.question.update(cx, |input, cx| input.set_value("", window, cx));
    self.chat.update(cx, |chat, cx| chat.ask(question, cx));
    self.scroll.scroll_to_bottom();
  }
}

fn render_exchange(ix: usize, exchange: &Exchange, is_answering: bool, cx: &App) -> Div {
  let theme = cx.theme();
  let answer = &exchange.answer;
  let is_waiting = is_answering && answer.parts == 0;
  let question = h_flex().justify_end().child(
    div()
      .max_w(rems(34.))
      .px_3()
      .py_2()
      .rounded(theme.radius_lg)
      .bg(theme.secondary)
      .text_color(theme.secondary_foreground)
      .whitespace_normal()
      .child(exchange.question.clone()),
  );
  let copied = answer.text.clone();
  let footer = (!is_answering && !answer.text.is_empty()).then(|| {
    h_flex()
      .gap_2()
      .text_xs()
      .text_color(theme.muted_foreground)
      .child(
        Button::new(("copy-answer", ix))
          .icon(AppIcon::Copy)
          .ghost()
          .xsmall()
          .tooltip("Copy the answer")
          .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
      )
      .children(answer.speed().map(|speed| format!("{speed:.0} tokens per second")))
  });
  v_flex()
    .gap_3()
    .child(question)
    .when(is_waiting, |el| {
      el.child(
        div()
          .text_sm()
          .text_color(theme.muted_foreground)
          .child("Loading the model…"),
      )
    })
    .when(!answer.thought.is_empty(), |el| {
      el.child(
        div()
          .pl_3()
          .border_l_2()
          .border_color(theme.border)
          .text_sm()
          .text_color(theme.muted_foreground)
          .whitespace_normal()
          .child(answer.thought.trim().to_string()),
      )
    })
    .when(!answer.text.is_empty(), |el| {
      let id = SharedString::from(format!("answer-{ix}"));
      el.child(TextView::markdown(id, answer.text.clone()).selectable(true))
    })
    .children(answer.problem.clone().map(|problem| {
      div()
        .text_sm()
        .text_color(theme.danger)
        .whitespace_normal()
        .child(problem)
    }))
    .children(footer)
}

impl Render for ChatPane {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let chat = self.chat.read(cx);
    let is_answering = chat.answering.is_some();
    let last = chat.exchanges.len().saturating_sub(1);
    let exchanges: Vec<Div> = chat
      .exchanges
      .iter()
      .enumerate()
      .map(|(ix, exchange)| render_exchange(ix, exchange, is_answering && ix == last, cx))
      .collect();
    let is_new = exchanges.is_empty();
    let theme = cx.theme();
    let conversation = if is_new {
      message(
        IconName::Bot,
        "Ask it anything",
        "Everything stays on this computer. The first answer takes longer, because the model has to be loaded.",
        cx,
      )
      .into_any_element()
    } else {
      div()
        .id("conversation")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&self.scroll)
        .child(v_flex().p_4().gap_6().children(exchanges))
        .into_any_element()
    };
    let send = if is_answering {
      Button::new("stop-answer")
        .size(rems(2.25))
        .icon(AppIcon::Stop)
        .outline()
        .tooltip("Stop")
        .on_click(cx.listener(|this, _, _, cx| this.chat.update(cx, Chat::stop)))
    } else {
      Button::new("send-question")
        .size(rems(2.25))
        .icon(IconName::ArrowUp)
        .primary()
        .tooltip("Send")
        .disabled(self.question.read(cx).value().trim().is_empty())
        .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
    };
    v_flex()
      .size_full()
      .child(div().flex_1().min_h_0().child(conversation))
      .child(
        h_flex()
          .items_end()
          .gap_2()
          .p_3()
          .border_t_1()
          .border_color(theme.border)
          .child(
            Button::new("new-chat")
              .size(rems(2.25))
              .icon(AppIcon::Trash)
              .ghost()
              .tooltip("Start over")
              .disabled(is_new)
              .on_click(cx.listener(|this, _, _, cx| this.chat.update(cx, Chat::clear))),
          )
          .child(
            div()
              .flex_1()
              .min_w_0()
              .child(Textarea::new(&self.question).aria_label("Question").w_full()),
          )
          .child(send),
      )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_answered_questions_are_remembered() {
    let exchange = |question: &str, text: &str| Exchange {
      question: question.into(),
      answer: Answer {
        text: text.into(),
        ..Answer::default()
      },
    };
    let chat = Chat {
      runner: RunnerKind::Docker,
      model: "ai/example".into(),
      exchanges: vec![exchange("one", "1"), exchange("two", "")],
      answering: None,
    };
    let history: Vec<_> = chat.history().into_iter().map(|message| message.content).collect();
    assert_eq!(history, ["one", "1"]);
  }

  #[test]
  fn an_answer_collects_its_parts() {
    let mut answer = Answer::default();
    let now = Instant::now();
    answer.add(now, Ok(ChatPart::Thought("hm".into())));
    answer.add(now, Ok(ChatPart::Text("He".into())));
    answer.add(now, Ok(ChatPart::Text("llo".into())));
    answer.add(now, Err(anyhow::anyhow!("gone")));
    assert_eq!((&*answer.thought, &*answer.text), ("hm", "Hello"));
    assert_eq!(answer.problem.as_deref(), Some("gone"));
    assert_eq!(answer.speed(), None);
    for second in 1..=8 {
      answer.add(now + Duration::from_secs(second), Ok(ChatPart::Text("!".into())));
    }
    assert!((answer.speed().unwrap() - 11. / 8.).abs() < 1e-9);
  }
}
