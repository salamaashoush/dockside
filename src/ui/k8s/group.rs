use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::v_flex;
use gpui_kit::{AnyView, App, Context, Render, SharedString, Subscription, Window, div, prelude::*};

use crate::services;
use crate::state::{CurrentView, docker_state};
use crate::ui::components::render_k8s_header;

type Build = Box<dyn Fn(&mut Window, &mut App) -> AnyView>;

pub struct GroupTab {
  label: SharedString,
  view: CurrentView,
  build: Build,
  /// Created on first visit, so unopened screens cost nothing.
  content: Option<AnyView>,
}

impl GroupTab {
  pub fn new<V: Render>(
    label: impl Into<SharedString>,
    view: CurrentView,
    build: impl Fn(&mut Window, &mut Context<'_, V>) -> V + 'static,
  ) -> Self {
    Self {
      label: label.into(),
      view,
      build: Box::new(move |window, cx| cx.new(|cx| build(window, cx)).into()),
      content: None,
    }
  }
}

/// Related kinds of object under one header with the cluster and namespace.
/// The current view decides the tab, so a deep link lands in its group.
pub struct ClusterGroup {
  tabs: Vec<GroupTab>,
  /// Shown when the group itself is opened rather than one of its tabs.
  last: usize,
  _state: Subscription,
}

impl ClusterGroup {
  pub fn new(tabs: Vec<GroupTab>, cx: &mut Context<'_, Self>) -> Self {
    Self {
      tabs,
      last: 0,
      _state: cx.subscribe(&docker_state(cx), |_, _, _, cx| cx.notify()),
    }
  }
}

impl Render for ClusterGroup {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let current = docker_state(cx).read(cx).current_view;
    if let Some(ix) = self.tabs.iter().position(|tab| tab.view == current) {
      self.last = ix;
    }
    let tab = &mut self.tabs[self.last];
    let build = &tab.build;
    let content = tab.content.get_or_insert_with(|| build(window, cx)).clone();

    let views: Vec<CurrentView> = self.tabs.iter().map(|tab| tab.view).collect();
    let tab_bar = TabBar::new("cluster-group")
      .underline()
      .px_4()
      .selected_index(self.last)
      .children(self.tabs.iter().map(|tab| Tab::new().label(tab.label.clone())))
      .on_click(move |ix: &usize, _, cx| {
        if let Some(view) = views.get(*ix) {
          services::set_view(*view, cx);
        }
      });
    v_flex()
      .size_full()
      .child(render_k8s_header(tab_bar, true, div(), cx))
      .child(div().flex_1().min_h_0().child(content))
  }
}
