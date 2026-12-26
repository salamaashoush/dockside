//! What everything writes, as one log.

use std::rc::Rc;

use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::v_flex;
use gpui_kit::{AnyView, App, Context, Render, Subscription, Window, div, prelude::*};

use super::components::{cluster_scopes, page_header};
use super::docker::engine_selector;
use super::resource::{LogRequest, LogsPane};
use crate::services;
use crate::state::{CurrentView, StateChanged, docker_state, settings_state};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writers {
  Containers,
  Pods,
}

const TABS: [(Writers, &str); 2] = [(Writers::Containers, "Containers"), (Writers::Pods, "Pods")];

/// Where the log comes from. Another one begins when any of it changes.
type Origin = (Writers, String, bool);

pub struct LogsPage {
  writers: Writers,
  /// Only while the page is open, since following costs a connection each.
  log: Option<(Origin, AnyView)>,
  _state: Subscription,
}

impl LogsPage {
  pub fn new(cx: &mut Context<'_, Self>) -> Self {
    Self {
      writers: Writers::Containers,
      log: None,
      _state: cx.subscribe(&docker_state(cx), |this, state, event: &StateChanged, cx| {
        if state.read(cx).current_view != CurrentView::Logs {
          this.log = None;
        } else if !matches!(event, StateChanged::ContainerDetailsUpdated) {
          cx.notify();
        }
      }),
    }
  }

  fn origin(&self, cx: &App) -> Origin {
    let state = docker_state(cx).read(cx);
    match self.writers {
      Writers::Containers => {
        let machine = format!("{:?}", state.active_machine);
        (self.writers, machine, state.docker_info.is_some())
      }
      Writers::Pods => {
        let context = state.current_kube_context_name().unwrap_or_default();
        let place = format!("{context} {}", state.selected_namespace);
        (self.writers, place, state.k8s_available)
      }
    }
  }
}

fn open_log(writers: Writers, window: &mut Window, cx: &mut App) -> AnyView {
  let start = Rc::new(move |_: LogRequest, chunks, cx: &mut App| match writers {
    Writers::Containers => services::follow_all_containers(chunks, cx),
    Writers::Pods => services::follow_all_pods(chunks, cx),
  });
  LogsPane::open(Vec::new(), false, start, window, cx).view
}

impl Render for LogsPage {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let has_kubernetes = settings_state(cx).read(cx).settings.kubernetes_enabled;
    if !has_kubernetes {
      self.writers = Writers::Containers;
    }
    let origin = self.origin(cx);
    let log = match &self.log {
      Some((known, log)) if *known == origin => log.clone(),
      _ => {
        let log = open_log(self.writers, window, cx);
        self.log = Some((origin, log.clone()));
        log
      }
    };
    let about = match self.writers {
      Writers::Containers => engine_selector(cx).into_any_element(),
      Writers::Pods => cluster_scopes(true, cx).into_any_element(),
    };
    let selected = TABS.iter().position(|(writers, _)| *writers == self.writers);
    let tabs = TabBar::new("writers")
      .underline()
      .px_4()
      .selected_index(selected.unwrap_or_default())
      .children(TABS.map(|(_, label)| Tab::new().label(label)))
      .on_click(cx.listener(|this, ix: &usize, _, cx| {
        this.writers = TABS[*ix].0;
        cx.notify();
      }));
    v_flex()
      .size_full()
      .child(page_header("Logs", about))
      .when(has_kubernetes, |el| el.child(tabs))
      .child(div().flex_1().min_h_0().child(log))
  }
}
