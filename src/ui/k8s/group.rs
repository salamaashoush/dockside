use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::{AnyView, App, Context, Render, SharedString, Subscription, Window, div, prelude::*};

use crate::services;
use crate::state::{CurrentView, DockerState, LoadState, docker_state};
use crate::ui::components::{cluster_scopes, page_header};
use crate::ui::pages;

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
      .children(self.tabs.iter().map(|tab| {
        let count = count_of(tab.view, docker_state(cx).read(cx));
        Tab::new()
          .label(tab.label.clone())
          .when_some(count, |tab, count| tab.suffix(count_label(count, cx)))
      }))
      .on_click(move |ix: &usize, _, cx| {
        if let Some(view) = views.get(*ix) {
          services::set_view(*view, cx);
        }
      });
    let view = self.tabs[self.last].view;
    let mut pages = pages::all().into_iter();
    let title = pages.find(|page| page.place != pages::Place::Tab && page.covers(view));
    let title = title.map_or("Kubernetes", |page| page.name);
    let has_namespace = view != CurrentView::Clusters;
    v_flex()
      .size_full()
      .child(page_header(title, cluster_scopes(has_namespace, cx)))
      .when(self.tabs.len() > 1, |el| el.child(tab_bar))
      .child(div().flex_1().min_h_0().child(content))
  }
}

/// How many there are, once that is known.
fn count_of(view: CurrentView, state: &DockerState) -> Option<usize> {
  use CurrentView as View;
  let (count, loaded) = match view {
    View::Pods => (state.pods.len(), &state.pods_state),
    View::Deployments => (state.deployments.len(), &state.deployments_state),
    View::StatefulSets => (state.statefulsets.len(), &state.statefulsets_state),
    View::DaemonSets => (state.daemonsets.len(), &state.daemonsets_state),
    View::Jobs => (state.jobs.len(), &state.jobs_state),
    View::CronJobs => (state.cronjobs.len(), &state.cronjobs_state),
    View::Services => (state.services.len(), &state.services_state),
    View::Ingresses => (state.ingresses.len(), &state.ingresses_state),
    View::Releases => (state.releases.len(), &state.releases_state),
    View::Forwards => return Some(state.forwards.len()),
    View::ConfigMaps => (state.configmaps.len(), &state.configmaps_state),
    View::Secrets => (state.secrets.len(), &state.secrets_state),
    View::Pvcs => (state.pvcs.len(), &state.pvcs_state),
    View::Cluster | View::Nodes => (state.nodes.len(), &state.nodes_state),
    View::Namespaces => (state.namespace_list.len(), &state.namespaces_state),
    View::Events => (state.events.len(), &state.events_state),
    _ => return None,
  };
  matches!(loaded, LoadState::Loaded).then_some(count)
}

fn count_label(count: usize, cx: &App) -> impl IntoElement + use<> {
  div()
    .pl_1p5()
    .text_xs()
    .text_color(cx.theme().muted_foreground)
    .child(count.to_string())
}
