//! Whether everything is all right, and what is running.

use std::rc::Rc;
use std::time::Duration;

use dockside_core::docker::{ContainerInfo, format_bytes};
use dockside_core::kubernetes::{DeploymentInfo, K8sKind, PodInfo};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{
  ActiveTheme, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  App, Context, Div, FontWeight, Render, SharedString, Stateful, Subscription, Task, Window, div, prelude::*, rems,
};

use super::activity::usage_cards;
use super::docker::containers::{container_status, published_ports};
use super::docker::engine_selector;
use super::resource::{Resource, section_title};
use crate::assets::AppIcon;
use crate::services;
use crate::state::{
  CurrentView, DetailTab, DockerState, FavoriteRef, ObjectRef, SettingsChanged, StateChanged, docker_state,
  settings_state,
};
use crate::ui::components::{Tone, header_title, render_page_header, status_dot};

/// Pods take a moment to start, which is nothing to worry about.
const SETTLING_SECONDS: i64 = 60;
/// Less isn't worth cleaning up for.
const WORTH_FREEING: i64 = 5 << 30;
const RUNNING_SHOWN: usize = 8;

type Open = Rc<dyn Fn(&mut App)>;

/// Something the user would want to know about without looking for it.
struct Problem {
  tone: Tone,
  name: SharedString,
  kind: &'static str,
  why: SharedString,
  open: Open,
}

pub struct DashboardView {
  _subscriptions: [Subscription; 2],
  _clock: Task<()>,
}

impl DashboardView {
  pub fn new(cx: &mut Context<'_, Self>) -> Self {
    let on_state = cx.subscribe(&docker_state(cx), |_, state, event: &StateChanged, cx| {
      let is_visible = state.read(cx).current_view == CurrentView::Dashboard;
      if is_visible && matches!(event, StateChanged::ViewChanged | StateChanged::Loading) {
        refresh(cx);
      }
      if is_visible {
        cx.notify();
      }
    });
    let on_settings = cx.subscribe(&settings_state(cx), |_, _, _: &SettingsChanged, cx| cx.notify());
    Self {
      _subscriptions: [on_state, on_settings],
      _clock: cx.spawn(async move |this, cx| {
        loop {
          cx.background_executor().timer(Duration::from_secs(5)).await;
          let refreshed = this.update(cx, |_, cx| {
            if docker_state(cx).read(cx).current_view == CurrentView::Dashboard {
              refresh(cx);
            }
          });
          if refreshed.is_err() {
            break;
          }
        }
      }),
    }
  }
}

fn refresh(cx: &mut App) {
  if docker_state(cx).read(cx).docker_info.is_some() {
    services::refresh_container_usage(cx);
  }
}

/// `docker stop` ends programs that ignore it with one of these.
fn was_stopped(status: &str) -> bool {
  status.starts_with("Exited (137)") || status.starts_with("Exited (143)")
}

fn is_alarming(tone: Tone) -> bool {
  matches!(tone, Tone::Danger | Tone::Warning)
}

fn problems(state: &DockerState, kubernetes_enabled: bool) -> Vec<Problem> {
  let show = |view: CurrentView| -> Open { Rc::new(move |cx| services::set_view(view, cx)) };
  let mut found = Vec::new();
  if let Some(error) = &state.docker_error {
    found.push(Problem {
      tone: Tone::Danger,
      name: "Docker".into(),
      kind: "Engine",
      why: error.clone().into(),
      open: show(CurrentView::Machines),
    });
  }
  if let Some(error) = state.k8s_error.as_ref().filter(|_| kubernetes_enabled) {
    found.push(Problem {
      tone: Tone::Danger,
      name: "Kubernetes".into(),
      kind: "Cluster",
      why: error.clone().into(),
      open: show(CurrentView::Clusters),
    });
  }
  for container in state.containers.iter().filter(|container| !container.is_kubernetes()) {
    let (why, tone) = container_status(container);
    let is_paused = container.state.is_paused();
    if is_alarming(tone) && !is_paused && !was_stopped(&container.status) {
      let id = container.id.clone();
      found.push(Problem {
        tone,
        name: container.name.clone().into(),
        kind: "Container",
        why,
        open: Rc::new(move |cx| services::open_container_tab(&id, DetailTab::Logs, cx)),
      });
    }
  }
  if kubernetes_enabled {
    found.extend(cluster_problems(state));
  }
  if let Some(usage) = &state.disk_usage {
    let free = usage.images_reclaimable + usage.containers_reclaimable + usage.build_cache_reclaimable;
    if free > WORTH_FREEING {
      found.push(Problem {
        tone: Tone::Info,
        name: "Disk space".into(),
        kind: "Engine",
        why: format!("{} are used by nothing", format_bytes(u64::try_from(free).unwrap_or(0))).into(),
        open: show(CurrentView::CleanUp),
      });
    }
  }
  found
}

/// How much is wrong, leaving out what is only worth knowing.
pub fn problem_count(cx: &App) -> usize {
  let has_kubernetes = settings_state(cx).read(cx).settings.kubernetes_enabled;
  let found = problems(docker_state(cx).read(cx), has_kubernetes);
  found.iter().filter(|problem| is_alarming(problem.tone)).count()
}

fn cluster_problems(state: &DockerState) -> Vec<Problem> {
  let open = |object: ObjectRef| -> Open { Rc::new(move |cx| services::open_object(&object, DetailTab::Info, cx)) };
  let mut found = Vec::new();
  for node in &state.nodes {
    if let Some((why, tone)) = Resource::status(node).filter(|(_, tone)| *tone == Tone::Danger) {
      let name = node.name.clone();
      found.push(Problem {
        tone,
        name: node.name.clone().into(),
        kind: "Node",
        why,
        open: Rc::new(move |cx| services::open_node(&name, cx)),
      });
    }
  }
  let mut pods: Vec<&PodInfo> = Vec::new();
  for pod in &state.pods {
    let has_settled = pod.age.seconds() > SETTLING_SECONDS;
    if let Some((why, tone)) = Resource::status(pod).filter(|(_, tone)| is_alarming(*tone) && has_settled) {
      pods.push(pod);
      found.push(Problem {
        tone,
        name: pod.name.clone().into(),
        kind: "Pod",
        why,
        open: open(ObjectRef::of(pod)),
      });
    }
  }
  // One whose pods are listed has said what is wrong already.
  let is_told = |deployment: &DeploymentInfo| {
    let prefix = format!("{}-", deployment.name);
    pods
      .iter()
      .any(|pod| pod.namespace == deployment.namespace && pod.name.starts_with(&prefix))
  };
  for deployment in state.deployments.iter().filter(|deployment| !is_told(deployment)) {
    let has_settled = deployment.age.seconds() > SETTLING_SECONDS;
    if let Some((why, tone)) = Resource::status(deployment).filter(|(_, tone)| is_alarming(*tone) && has_settled) {
      found.push(Problem {
        tone,
        name: deployment.name.clone().into(),
        kind: "Deployment",
        why,
        open: open(ObjectRef::of(deployment)),
      });
    }
  }
  found
}

/// A line of a list that opens what it is about.
fn row(id: impl Into<SharedString>, name: &SharedString, open: Open, cx: &App) -> Stateful<Div> {
  let theme = cx.theme();
  let hover = theme.list_hover;
  h_flex()
    .id(id.into())
    .role(gpui_kit::Role::Button)
    .aria_label(name.clone())
    .w_full()
    .gap_3()
    .px_3()
    .py_2()
    .text_sm()
    .cursor_pointer()
    .hover(move |el| el.bg(hover))
    .on_click(move |_, _, cx| open(cx))
}

/// A bordered list with lines between its rows.
fn list(rows: Vec<Stateful<Div>>, cx: &App) -> Div {
  let theme = cx.theme();
  let border = theme.border;
  v_flex()
    .border_1()
    .border_color(border)
    .rounded(theme.radius)
    .overflow_hidden()
    .children(
      rows
        .into_iter()
        .enumerate()
        .map(|(ix, row)| row.when(ix > 0, |row| row.border_t_1().border_color(border))),
    )
}

fn note(text: impl Into<SharedString>, cx: &App) -> Div {
  div()
    .text_sm()
    .text_color(cx.theme().muted_foreground)
    .child(text.into())
}

fn section(title: &'static str, content: impl IntoElement) -> Div {
  v_flex().gap_2().child(section_title(title)).child(content)
}

fn render_problems(state: &DockerState, kubernetes_enabled: bool, cx: &App) -> Div {
  let muted = cx.theme().muted_foreground;
  let found = problems(state, kubernetes_enabled);
  if found.is_empty() {
    let is_known = state.docker_info.is_some();
    let text = if is_known {
      "Everything is running as it should."
    } else {
      "Connecting…"
    };
    let tone = if is_known { Tone::Success } else { Tone::Neutral };
    return section(
      "Needs attention",
      h_flex().gap_2().child(status_dot(tone, cx)).child(note(text, cx)),
    );
  }
  let rows = found.into_iter().enumerate().map(|(ix, problem)| {
    row(format!("problem-{ix}"), &problem.name, problem.open, cx)
      .child(status_dot(problem.tone, cx))
      .child(div().w(rems(16.)).flex_shrink_0().truncate().child(problem.name))
      .child(div().w(rems(6.)).flex_shrink_0().text_color(muted).child(problem.kind))
      .child(div().flex_1().min_w_0().truncate().child(problem.why))
      .child(Icon::new(IconName::ChevronRight).small().text_color(muted))
  });
  section("Needs attention", list(rows.collect(), cx))
}

fn render_running(state: &DockerState, cx: &App) -> Div {
  let muted = cx.theme().muted_foreground;
  let usage = |container: &ContainerInfo| state.container_usage.get(&container.id).copied().unwrap_or_default();
  let mut running: Vec<&ContainerInfo> = state
    .containers
    .iter()
    .filter(|container| container.state.is_running() && !container.is_kubernetes())
    .collect();
  let cpu = |container: &ContainerInfo| usage(container).cpu_percent.unwrap_or(0.);
  running.sort_by(|a, b| cpu(b).total_cmp(&cpu(a)).then_with(|| a.name.cmp(&b.name)));
  if running.is_empty() {
    return section("Running containers", note("None.", cx));
  }
  let hidden = running.len().saturating_sub(RUNNING_SHOWN);
  let rows = running.into_iter().take(RUNNING_SHOWN).map(|container| {
    let (_, tone) = container_status(container);
    let id = container.id.clone();
    let open: Open = Rc::new(move |cx| services::open_container_tab(&id, DetailTab::Info, cx));
    let name = SharedString::from(container.name.clone());
    let links = published_ports(container).into_iter().filter(|(.., is_tcp)| *is_tcp);
    let links = links.take(3).map(|(public, ..)| {
      Button::new(SharedString::from(format!("{}-{public}", container.id)))
        .label(format!(":{public}"))
        .link()
        .small()
        .tooltip(format!("Open http://localhost:{public}"))
        .on_click(move |_, _, cx| {
          cx.stop_propagation();
          cx.open_url(&format!("http://localhost:{public}"));
        })
    });
    let usage = usage(container);
    let number = |text: String| {
      div()
        .w(rems(5.5))
        .flex_shrink_0()
        .text_right()
        .text_color(muted)
        .child(text)
    };
    row(format!("running-{}", container.id), &name, open, cx)
      .child(status_dot(tone, cx))
      .child(div().w(rems(16.)).flex_shrink_0().truncate().child(name.clone()))
      .child(
        div()
          .flex_1()
          .min_w_0()
          .truncate()
          .text_color(muted)
          .child(container.image.clone()),
      )
      .child(h_flex().gap_2().children(links))
      .child(number(
        usage.cpu_percent.map(|cpu| format!("{cpu:.1}%")).unwrap_or_default(),
      ))
      .child(number(if usage.memory > 0 {
        format_bytes(usage.memory)
      } else {
        String::new()
      }))
  });
  let rows = list(rows.collect(), cx);
  let more = (hidden > 0).then(|| {
    h_flex().child(
      Button::new("all-containers")
        .label(format!("Show {hidden} more"))
        .link()
        .small()
        .on_click(|_, _, cx| services::set_view(CurrentView::Containers, cx)),
    )
  });
  section("Running containers", v_flex().gap_2().child(rows).children(more))
}

/// How many there are of everything, each leading to its page.
fn render_counts(state: &DockerState, kubernetes_enabled: bool, cx: &App) -> Div {
  let theme = cx.theme();
  let own = state.containers.iter().filter(|container| !container.is_kubernetes());
  let mut counts = vec![
    ("Containers", own.count(), CurrentView::Containers),
    ("Images", state.images.len(), CurrentView::Images),
    ("Volumes", state.volumes.len(), CurrentView::Volumes),
    ("Networks", state.networks.len(), CurrentView::Networks),
    ("Models", state.models.len(), CurrentView::Models),
  ];
  if kubernetes_enabled && state.k8s_available {
    counts.extend([
      ("Pods", state.pods.len(), CurrentView::Pods),
      ("Deployments", state.deployments.len(), CurrentView::Deployments),
      ("Services", state.services.len(), CurrentView::Services),
    ]);
  }
  let (border, radius, muted, hover) = (theme.border, theme.radius, theme.muted_foreground, theme.list_hover);
  h_flex()
    .flex_wrap()
    .gap_2()
    .children(counts.into_iter().map(|(label, count, view)| {
      h_flex()
        .id(label)
        .role(gpui_kit::Role::Button)
        .aria_label(format!("{count} {label}"))
        .gap_2()
        .px_3()
        .py_1()
        .border_1()
        .border_color(border)
        .rounded(radius)
        .text_sm()
        .cursor_pointer()
        .hover(move |el| el.bg(hover))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(count.to_string()))
        .child(div().text_color(muted).child(label))
        .on_click(move |_, _, cx| services::set_view(view, cx))
    }))
}

fn favorite_icon(favorite: &FavoriteRef) -> AppIcon {
  match favorite {
    FavoriteRef::Container { .. } => AppIcon::Container,
    FavoriteRef::Image { .. } => AppIcon::Image,
    FavoriteRef::Volume { .. } | FavoriteRef::Pvc { .. } => AppIcon::Volume,
    FavoriteRef::Network { .. } => AppIcon::Network,
    FavoriteRef::Pod { .. } | FavoriteRef::Job { .. } | FavoriteRef::CronJob { .. } => AppIcon::Pod,
    FavoriteRef::Deployment { .. } | FavoriteRef::StatefulSet { .. } | FavoriteRef::DaemonSet { .. } => {
      AppIcon::Deployment
    }
    FavoriteRef::Service { .. } | FavoriteRef::Ingress { .. } => AppIcon::Service,
    FavoriteRef::Secret { .. } | FavoriteRef::ConfigMap { .. } => AppIcon::Config,
    FavoriteRef::Node { .. } | FavoriteRef::Machine { .. } => AppIcon::Machine,
  }
}

fn render_pinned(favorites: &[FavoriteRef], cx: &App) -> Div {
  if favorites.is_empty() {
    let hint = "Nothing yet. “Pin to dashboard” is in the menu of every row.";
    return section("Pinned", note(hint, cx));
  }
  let muted = cx.theme().muted_foreground;
  let rows = favorites.iter().enumerate().map(|(ix, favorite)| {
    let (opened, unpinned) = (favorite.clone(), favorite.clone());
    let name = SharedString::from(favorite.label().to_string());
    let open: Open = Rc::new(move |cx| services::open_favorite(&opened, cx));
    row(format!("pinned-{ix}"), &name, open, cx)
      .child(Icon::new(favorite_icon(favorite)).small().text_color(muted))
      .child(div().flex_1().min_w_0().truncate().child(name.clone()))
      .child(div().text_color(muted).child(favorite.kind_label().to_string()))
      .child(
        Button::new(("unpin", ix))
          .icon(IconName::Close)
          .ghost()
          .xsmall()
          .tooltip(format!("Unpin {name}"))
          .on_click(move |_, _, cx| {
            cx.stop_propagation();
            services::toggle_favorite(unpinned.clone(), cx);
          }),
      )
  });
  section("Pinned", list(rows.collect(), cx))
}

fn refresh_all(cx: &mut App) {
  services::refresh_containers(cx);
  services::refresh_images(cx);
  services::refresh_volumes(cx);
  services::refresh_networks(cx);
  services::refresh_models(cx);
  services::refresh_disk_usage(cx);
  if settings_state(cx).read(cx).settings.kubernetes_enabled {
    for kind in [K8sKind::Pod, K8sKind::Deployment, K8sKind::Service] {
      services::refresh_kind(kind, cx);
    }
    services::refresh_nodes(cx);
  }
  refresh(cx);
}

impl Render for DashboardView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let settings = &settings_state(cx).read(cx).settings;
    let kubernetes_enabled = settings.kubernetes_enabled;
    let pinned = render_pinned(&settings.favorites, cx);
    let state = docker_state(cx);
    let state = state.read(cx);
    let content = v_flex()
      .px_4()
      .py_4()
      .gap_6()
      .child(render_counts(state, kubernetes_enabled, cx))
      .child(render_problems(state, kubernetes_enabled, cx))
      .when(state.docker_info.is_some(), |el| {
        el.child(section("Containers use", usage_cards(cx)))
          .child(render_running(state, cx))
      })
      .child(pinned);
    let tools = h_flex()
      .gap_2()
      .child(
        Button::new("refresh-dashboard")
          .icon(AppIcon::Refresh)
          .ghost()
          .small()
          .tooltip("Refresh")
          .on_click(|_, _, cx| refresh_all(cx)),
      )
      .child(engine_selector(cx));
    v_flex()
      .size_full()
      .child(render_page_header(header_title("Dashboard", "", cx), tools, cx))
      .child(
        div()
          .id("dashboard")
          .flex_1()
          .min_h_0()
          .overflow_y_scrollbar()
          .child(content),
      )
  }
}

#[cfg(test)]
mod tests {
  use dockside_core::docker::ContainerState;

  use super::*;

  fn container(name: &str, state: ContainerState, status: &str) -> ContainerInfo {
    ContainerInfo {
      id: name.into(),
      name: name.into(),
      image: String::new(),
      image_id: String::new(),
      state,
      status: status.into(),
      created: None,
      ports: Vec::new(),
      labels: std::collections::HashMap::new(),
      command: None,
      size_rw: None,
      size_root_fs: None,
      volumes_used: Vec::new(),
      networks_used: Vec::new(),
      bridge_ip: None,
    }
  }

  fn names(state: &DockerState) -> Vec<String> {
    let found = problems(state, true).into_iter();
    found.map(|problem| problem.name.to_string()).collect()
  }

  #[test]
  fn only_what_went_wrong_needs_attention() {
    let mut state = DockerState::new();
    let mut in_cluster = container("in-cluster", ContainerState::Exited, "Exited (1) 1 hour ago");
    in_cluster.labels.insert("io.kubernetes.pod.uid".into(), "1".into());
    state.containers = vec![
      container("fine", ContainerState::Running, "Up 5 minutes (healthy)"),
      container("ill", ContainerState::Running, "Up 5 minutes (unhealthy)"),
      container("crashed", ContainerState::Exited, "Exited (1) 1 hour ago"),
      container("done", ContainerState::Exited, "Exited (0) 1 hour ago"),
      container("stopped", ContainerState::Exited, "Exited (137) 1 hour ago"),
      container("paused", ContainerState::Paused, "Up 5 minutes (Paused)"),
      in_cluster,
    ];
    assert_eq!(names(&state), ["ill", "crashed"]);
    state.docker_error = Some("no answer".into());
    assert_eq!(names(&state)[0], "Docker");
  }

  #[test]
  fn space_is_mentioned_once_it_is_worth_it() {
    let mut state = DockerState::new();
    let usage = |images_reclaimable| dockside_core::docker::DiskUsageSummary {
      images_reclaimable,
      ..Default::default()
    };
    state.disk_usage = Some(usage(1 << 30));
    assert_eq!(names(&state), Vec::<String>::new());
    state.disk_usage = Some(usage(20 << 30));
    assert_eq!(names(&state), ["Disk space"]);
  }
}
