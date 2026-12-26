//! The window: the sidebar, the current page, and the keys that work on both.

use std::collections::HashMap;

use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, notification::NotificationType, theme::Theme, v_flex};
use gpui_kit::{AnyView, App, Context, FocusHandle, Focusable, Global, Render, SharedString, Window, div, prelude::*};

use dockside_core::kubernetes::{
  ConfigMapInfo, CronJobInfo, DaemonSetInfo, DeploymentInfo, EventInfo, HelmRelease, IngressInfo, JobInfo,
  KubeContextInfo, NamespaceInfo, NodeInfo, PodInfo, PvcInfo, SecretInfo, ServiceInfo, StatefulSetInfo,
};

use crate::keybindings::{
  CONTEXT, DeleteSelected, FocusSearch, InspectSelected, NewResource, OpenFinder, OpenTerminal, Refresh,
  RestartSelected, ShowKeyboardShortcuts, StartSelected, StopSelected, ViewLogs,
};
use crate::menus::About;
use crate::services::{self, DispatcherEvent, dispatcher};
use crate::state::{CurrentView, DetailTab, Forward, StateChanged, docker_state, settings_state};
use crate::ui::dashboard::DashboardView;
use crate::ui::docker::DockerPage;
use crate::ui::k8s::{ClusterGroup, GroupTab};
use crate::ui::pages::{self, Place};
use crate::ui::resource::{Resource, ResourceScreen};
use crate::ui::settings::SettingsView;
use crate::ui::{about, activity, catalog, clean_up, finder, setup_dialog, shortcuts, sidebar, task_bar};

/// Where the keys work when nothing else has the focus.
pub struct MainFocus(pub FocusHandle);

impl Global for MainFocus {}

pub struct DocksideApp {
  /// The pages opened so far, by the view that stands for them. They keep
  /// what was typed or selected in them.
  pages: HashMap<CurrentView, AnyView>,
  focus_handle: FocusHandle,
  /// The first load has finished. Later ones are retries.
  has_loaded: bool,
}

fn docker_page<R: Resource>(title: &'static str, window: &mut Window, cx: &mut App) -> AnyView {
  cx.new(|cx| DockerPage::<R>::new(title, window, cx)).into()
}

fn cluster_page(tabs: Vec<GroupTab>, cx: &mut App) -> AnyView {
  cx.new(|cx| ClusterGroup::new(tabs, cx)).into()
}

fn tab<R: Resource>(label: &'static str, view: CurrentView) -> GroupTab {
  GroupTab::new(label, view, ResourceScreen::<R>::new)
}

fn build_page(view: CurrentView, name: &'static str, window: &mut Window, cx: &mut App) -> AnyView {
  use CurrentView as View;
  match view {
    View::ActivityMonitor => {
      let page = cx.new(|cx| DockerPage::<activity::Consumer>::new(name, window, cx).above(activity::above));
      page.into()
    }
    View::Logs => cx.new(crate::ui::logs_page::LogsPage::new).into(),
    View::CleanUp => {
      let page = cx.new(|cx| DockerPage::<clean_up::Leftover>::new(name, window, cx).above(clean_up::above));
      page.into()
    }
    View::Containers => docker_page::<dockside_core::docker::ContainerInfo>(name, window, cx),
    View::Compose => docker_page::<dockside_core::docker::ComposeProject>(name, window, cx),
    View::Builds => docker_page::<dockside_core::docker::BuildRecord>(name, window, cx),
    View::Images => docker_page::<dockside_core::docker::ImageInfo>(name, window, cx),
    View::Volumes => docker_page::<dockside_core::docker::VolumeInfo>(name, window, cx),
    View::Networks => docker_page::<dockside_core::docker::NetworkInfo>(name, window, cx),
    View::Machines => docker_page::<dockside_core::colima::Machine>(name, window, cx),
    View::Models => docker_page::<dockside_core::models::ModelInfo>(name, window, cx),
    View::Settings => cx.new(|cx| SettingsView::new(window, cx)).into(),
    View::Clusters => cluster_page(vec![tab::<KubeContextInfo>("Clusters", view)], cx),
    View::Cluster | View::Nodes | View::Events | View::Namespaces => cluster_page(
      vec![
        tab::<NodeInfo>("Nodes", View::Nodes),
        tab::<EventInfo>("Events", View::Events),
        tab::<NamespaceInfo>("Namespaces", View::Namespaces),
      ],
      cx,
    ),
    View::Workloads
    | View::Pods
    | View::Deployments
    | View::StatefulSets
    | View::DaemonSets
    | View::Jobs
    | View::CronJobs => cluster_page(
      vec![
        tab::<PodInfo>("Pods", View::Pods),
        tab::<DeploymentInfo>("Deployments", View::Deployments),
        tab::<StatefulSetInfo>("Stateful sets", View::StatefulSets),
        tab::<DaemonSetInfo>("Daemon sets", View::DaemonSets),
        tab::<JobInfo>("Jobs", View::Jobs),
        tab::<CronJobInfo>("Cron jobs", View::CronJobs),
      ],
      cx,
    ),
    View::Networking | View::Services | View::Ingresses | View::Forwards => cluster_page(
      vec![
        tab::<ServiceInfo>("Services", View::Services),
        tab::<IngressInfo>("Ingresses", View::Ingresses),
        tab::<Forward>("Port forwards", View::Forwards),
      ],
      cx,
    ),
    View::Config | View::ConfigMaps | View::Secrets => cluster_page(
      vec![
        tab::<ConfigMapInfo>("Config maps", View::ConfigMaps),
        tab::<SecretInfo>("Secrets", View::Secrets),
      ],
      cx,
    ),
    View::Releases => cluster_page(vec![tab::<HelmRelease>("Helm", View::Releases)], cx),
    View::Storage | View::Pvcs => cluster_page(vec![tab::<PvcInfo>("Volume claims", View::Pvcs)], cx),
    View::Dashboard => cx.new(DashboardView::new).into(),
  }
}

impl DocksideApp {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    cx.subscribe_in(&docker_state(cx), window, |this, state, event, window, cx| {
      if matches!(event, StateChanged::Loading) {
        let is_first = !std::mem::replace(&mut this.has_loaded, true);
        let is_starting = settings_state(cx).read(cx).settings.colima_starts_with_app;
        if is_first && state.read(cx).docker_info.is_none() && !is_starting && !services::is_demo() {
          setup_dialog::open(window, cx);
        }
      }
      if matches!(event, StateChanged::ViewChanged | StateChanged::Loading) {
        let view = state.read(cx).current_view;
        if matches!(view, CurrentView::Dashboard | CurrentView::CleanUp) {
          services::refresh_disk_usage(cx);
        }
      }
      // The sidebar counts what is wrong.
      cx.notify();
    })
    .detach();
    // What had the focus may be gone, such as with its page. Without any focus
    // no key would do anything.
    cx.on_focus_lost(window, |this, window, cx| this.focus_handle.focus(window, cx))
      .detach();
    cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
    window
      .observe_window_appearance(|_, cx| services::apply_theme(cx))
      .detach();
    cx.subscribe_in(&dispatcher(cx), window, |_, _, event, window, cx| {
      let (kind, message) = match event {
        DispatcherEvent::TaskCompleted { message } => {
          if !settings_state(cx).read(cx).settings.show_notifications {
            return;
          }
          (NotificationType::Success, message)
        }
        DispatcherEvent::TaskFailed { error } => (NotificationType::Error, error),
      };
      window.push_notification((kind, SharedString::from(message.clone())), cx);
    })
    .detach();

    let focus_handle = cx.focus_handle();
    focus_handle.focus(window, cx);
    cx.set_global(MainFocus(focus_handle.clone()));
    Self {
      pages: HashMap::new(),
      focus_handle,
      has_loaded: false,
    }
  }
}

impl Focusable for DocksideApp {
  fn focus_handle(&self, _cx: &App) -> FocusHandle {
    self.focus_handle.clone()
  }
}

impl Render for DocksideApp {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let current = docker_state(cx).read(cx).current_view;
    let mut pages = pages::all().into_iter();
    let page = pages.find(|page| page.place != Place::Tab && page.covers(current));
    let page = page.map(|page| {
      let opened = self.pages.entry(page.view);
      opened
        .or_insert_with(|| build_page(page.view, page.name, window, cx))
        .clone()
    });
    let go_to = pages::available(cx).into_iter();
    let go_to = go_to.filter_map(|page| Some((page.view, page.action?)));
    go_to
      .fold(h_flex(), |el, (view, action)| {
        el.on_boxed_action(action.as_ref(), move |_, _, cx| services::set_view(view, cx))
      })
      .id("dockside-app")
      .key_context(CONTEXT)
      .track_focus(&self.focus_handle)
      .size_full()
      .overflow_hidden()
      .bg(cx.theme().background)
      .on_action(|_: &About, window, cx| about::open_about(window, cx))
      .on_action(|_: &Refresh, _, cx| services::load_initial_data(cx))
      .on_action(|_: &ShowKeyboardShortcuts, window, cx| shortcuts::open(window, cx))
      .on_action(|_: &OpenFinder, window, cx| finder::open(window, cx))
      // Pages with a list handle this themselves.
      .on_action(|_: &FocusSearch, window, cx| finder::open(window, cx))
      .on_action(|_: &NewResource, window, cx| catalog::create(window, cx))
      .on_action(|_: &StartSelected, window, cx| {
        catalog::run_on_selection("start", &["Start", "Run now"], window, cx);
      })
      .on_action(|_: &StopSelected, window, cx| catalog::run_on_selection("stop", &["Stop"], window, cx))
      .on_action(|_: &RestartSelected, window, cx| {
        catalog::run_on_selection("restart", &["Restart", "Rolling restart", "Restart Docker"], window, cx);
      })
      .on_action(|_: &DeleteSelected, window, cx| {
        catalog::run_on_selection("delete", &["Delete…", "Remove…", "Take down…"], window, cx);
      })
      .on_action(|_: &ViewLogs, _, cx| catalog::show_tab_of_selection("logs", &[DetailTab::Logs], cx))
      .on_action(|_: &OpenTerminal, _, cx| catalog::show_tab_of_selection("terminal", &[DetailTab::Terminal], cx))
      .on_action(|_: &InspectSelected, _, cx| {
        catalog::show_tab_of_selection("details", &[DetailTab::Inspect, DetailTab::Yaml, DetailTab::Info], cx);
      })
      .child(div().h_full().flex_shrink_0().child(sidebar::render(window, cx)))
      .child(
        v_flex()
          .flex_1()
          .min_w_0()
          .h_full()
          .overflow_hidden()
          .child(div().flex_1().min_h_0().overflow_hidden().children(page))
          .children(task_bar::render(cx)),
      )
  }
}
