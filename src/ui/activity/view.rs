// Allow precision loss for display formatting of resource statistics
#![allow(clippy::cast_precision_loss)]

use gpui_kit::component::{Icon, h_flex, scroll::ScrollableElement, theme::ActiveTheme, v_flex};
use gpui_kit::{AnyElement, Context, Entity, Hsla, Render, Styled, Window, div, prelude::*, px};
use smol::Timer;
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::time::Duration;

use crate::assets::AppIcon;
use crate::services;
use crate::state::{CurrentView, DockerState, docker_state, settings_state};
use crate::ui::components::{PAGE_INSET, PageHeader, empty_state, render_loading};
use dockside_core::docker::{AggregateStats, ContainerStats, StatsRate, StatsSampler, format_bytes, format_rate};
use dockside_core::kubernetes::K8sKind;
use dockside_core::kubernetes::PodPhase;

const PER_ROW_SAMPLES: usize = 60;

/// Activity monitor showing container resource usage
pub struct ActivityMonitorView {
  docker_state: Entity<DockerState>,
  stats: AggregateStats,
  expanded: bool,
  is_loading: bool,
  // History for mini charts (last 60 samples)
  cpu_history: Vec<f64>,
  memory_history: Vec<u64>,
  network_history: Vec<u64>,
  disk_history: Vec<u64>,
  /// Per-container CPU% ring buffer keyed by container id. Trimmed to
  /// `PER_ROW_SAMPLES` so the inline row sparkline matches the bottom
  /// summary cards.
  cpu_history_per: HashMap<String, VecDeque<f64>>,
  sampler: StatsSampler,
  rates: HashMap<String, StatsRate>,
  k8s_expanded: bool,
  machines_expanded: bool,
}

impl ActivityMonitorView {
  pub fn new(_window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    // Get refresh interval from settings
    let refresh_interval = settings_state(cx).read(cx).settings.stats_refresh_interval;
    let docker_state_entity = docker_state(cx);

    // Re-render whenever the runtime signals it changed: container
    // ticks, Kubernetes pod/node/metrics refreshes, machine refreshes,
    // and context switches (services clear + refetch on switch — we
    // just react and re-render the new context's numbers).
    cx.subscribe(
      &docker_state_entity,
      |_this, state, event: &crate::state::StateChanged, cx| {
        use crate::state::StateChanged::{
          ContainersUpdated, KubeContextSwitched, MachinesUpdated, NodeMetricsUpdated, NodesUpdated, ObjectsUpdated,
          PodMetricsUpdated,
        };
        if matches!(event, crate::state::StateChanged::ViewChanged)
          && state.read(cx).current_view == CurrentView::ActivityMonitor
        {
          Self::refresh_stats(cx);
          Self::refresh_runtime(cx);
        }
        if matches!(
          event,
          ContainersUpdated
            | ObjectsUpdated(K8sKind::Pod)
            | NodesUpdated
            | NodeMetricsUpdated
            | PodMetricsUpdated
            | MachinesUpdated
            | KubeContextSwitched
        ) {
          cx.notify();
        }
      },
    )
    .detach();

    // Start periodic refresh
    cx.spawn(async move |this, cx| {
      loop {
        // Wait for configured refresh interval
        Timer::after(Duration::from_secs(refresh_interval)).await;

        // Off-screen this view stays idle; opening it refreshes at once.
        let Ok(visible) = this.update(cx, |this, cx| {
          this.docker_state.read(cx).current_view == CurrentView::ActivityMonitor
        }) else {
          break;
        };
        if visible {
          let _ = this.update(cx, |_this, cx| {
            Self::refresh_stats(cx);
            Self::refresh_runtime(cx);
          });
        }
      }
    })
    .detach();

    // Initial refresh
    let view = Self {
      docker_state: docker_state(cx),
      stats: AggregateStats::default(),
      expanded: true,
      is_loading: true,
      cpu_history: Vec::with_capacity(60),
      memory_history: Vec::with_capacity(60),
      network_history: Vec::with_capacity(60),
      disk_history: Vec::with_capacity(60),
      cpu_history_per: HashMap::new(),
      sampler: StatsSampler::default(),
      rates: HashMap::new(),
      k8s_expanded: true,
      machines_expanded: true,
    };

    if view.docker_state.read(cx).current_view == CurrentView::ActivityMonitor {
      Self::refresh_stats(cx);
      Self::refresh_runtime(cx);
    }
    view
  }

  /// Trigger the generation-guarded refresh services for the non-Docker
  /// runtime data shown here. Each service drops stale responses on a
  /// context switch itself — we never touch the guard.
  fn refresh_runtime(cx: &mut Context<'_, Self>) {
    let settings = settings_state(cx).read(cx).settings.clone();
    if settings.colima_enabled {
      services::refresh_machines(cx);
    }
    if settings.kubernetes_enabled {
      services::refresh_kind(K8sKind::Pod, cx);
      services::refresh_nodes(cx);
      services::refresh_node_metrics(cx);
      services::refresh_pod_metrics(cx);
    }
  }

  fn refresh_stats(cx: &mut Context<'_, Self>) {
    let tokio_handle = services::Tokio::runtime_handle();
    let client = services::docker_client();

    cx.spawn(async move |this, cx| {
      let stats = cx
        .background_executor()
        .spawn(async move {
          tokio_handle.block_on(async {
            let guard = client.read().await;
            match guard.as_ref() {
              Some(docker) => docker.get_all_container_stats().await.ok(),
              None => None,
            }
          })
        })
        .await;

      let _ = this.update(cx, |this, cx| {
        this.is_loading = false;
        if let Some(stats) = stats {
          this
            .sampler
            .retain(|id| stats.container_stats.iter().any(|s| s.id == id));
          this.rates = stats
            .container_stats
            .iter()
            .filter_map(|s| this.sampler.sample(s).map(|r| (s.id.clone(), r)))
            .collect();
          let total = this.total_rate();

          if !this.rates.is_empty() {
            this.cpu_history.push(total.cpu_percent);
            this.memory_history.push(stats.total_memory);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
              this.network_history.push(total.network_bytes_per_sec as u64);
              this.disk_history.push(total.disk_bytes_per_sec as u64);
            }
          }
          for history in [
            &mut this.memory_history,
            &mut this.network_history,
            &mut this.disk_history,
          ] {
            if history.len() > 60 {
              history.remove(0);
            }
          }
          if this.cpu_history.len() > 60 {
            this.cpu_history.remove(0);
          }

          // Per-container CPU history: append the latest sample for
          // every container reporting stats this tick, then drop any
          // entries no longer present so containers that disappear
          // don't keep stale ring buffers around forever.
          for (id, rate) in &this.rates {
            let entry = this
              .cpu_history_per
              .entry(id.clone())
              .or_insert_with(|| VecDeque::with_capacity(PER_ROW_SAMPLES));
            entry.push_back(rate.cpu_percent);
            while entry.len() > PER_ROW_SAMPLES {
              entry.pop_front();
            }
          }
          let alive: std::collections::HashSet<&str> = stats.container_stats.iter().map(|s| s.id.as_str()).collect();
          this.cpu_history_per.retain(|id, _| alive.contains(id.as_str()));

          this.stats = stats;
        }
        cx.notify();
      });
    })
    .detach();
  }

  fn total_rate(&self) -> StatsRate {
    self.rates.values().fold(StatsRate::default(), |acc, r| StatsRate {
      cpu_percent: acc.cpu_percent + r.cpu_percent,
      network_bytes_per_sec: acc.network_bytes_per_sec + r.network_bytes_per_sec,
      disk_bytes_per_sec: acc.disk_bytes_per_sec + r.disk_bytes_per_sec,
    })
  }

  /// Fixed metric columns shared by the group header, the column titles
  /// and every row so the numbers line up.
  fn metric_cells(
    cpu: AnyElement,
    spark: AnyElement,
    mem: AnyElement,
    net: AnyElement,
    disk: AnyElement,
  ) -> gpui_kit::Div {
    let cell = |w: f32, el: AnyElement| div().w(px(w)).flex_shrink_0().flex().justify_end().child(el);
    h_flex()
      .flex_shrink_0()
      .gap(px(12.))
      .items_center()
      .child(cell(64., cpu))
      .child(cell(48., spark))
      .child(cell(96., mem))
      .child(cell(96., net))
      .child(cell(96., disk))
  }

  fn render_container_group(&self, cx: &Context<'_, Self>) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let expanded = self.expanded;
    let total = self.total_rate();
    let total_memory: u64 = self.stats.container_stats.iter().map(|s| s.memory_usage).sum();
    let have_rates = !self.rates.is_empty();
    let dash = || "—".to_string();

    let strong = |text: String| {
      div()
        .text_sm()
        .text_color(colors.foreground)
        .child(text)
        .into_any_element()
    };
    let title = |text: &'static str| {
      div()
        .text_xs()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(colors.muted_foreground)
        .child(text)
        .into_any_element()
    };

    let header = h_flex()
      .id("containers-group")
      .w_full()
      .h(px(36.))
      .px(px(PAGE_INSET))
      .gap(px(8.))
      .items_center()
      .cursor_pointer()
      .hover(|el| el.bg(colors.list_hover))
      .on_click(cx.listener(|this, _ev, _window, cx| {
        this.expanded = !this.expanded;
        cx.notify();
      }))
      .child(
        Icon::new(if expanded {
          AppIcon::ChevronDown
        } else {
          AppIcon::ChevronRight
        })
        .size(px(14.))
        .text_color(colors.muted_foreground),
      )
      .child(
        Icon::new(AppIcon::Container)
          .size(px(16.))
          .text_color(colors.foreground),
      )
      .child(
        div()
          .flex_1()
          .min_w_0()
          .text_sm()
          .font_weight(gpui_kit::FontWeight::MEDIUM)
          .text_color(colors.foreground)
          .child(format!("Containers ({})", self.stats.container_stats.len())),
      )
      .child(Self::metric_cells(
        strong(if have_rates {
          format!("{:.1}%", total.cpu_percent)
        } else {
          dash()
        }),
        div().into_any_element(),
        strong(format_bytes(total_memory)),
        strong(if have_rates {
          format_rate(total.network_bytes_per_sec)
        } else {
          dash()
        }),
        strong(if have_rates {
          format_rate(total.disk_bytes_per_sec)
        } else {
          dash()
        }),
      ));

    let column_titles = h_flex()
      .w_full()
      .h(px(28.))
      .pl(px(PAGE_INSET + 46.))
      .pr(px(PAGE_INSET))
      .gap(px(8.))
      .items_center()
      .child(div().flex_1().child(title("Name")))
      .child(Self::metric_cells(
        title("CPU"),
        div().into_any_element(),
        title("Memory"),
        title("Network"),
        title("Disk I/O"),
      ));

    v_flex().w_full().child(header).when(expanded, |el| {
      el.child(column_titles)
        .children(self.stats.container_stats.iter().map(|stats| {
          let series: Vec<f64> = self
            .cpu_history_per
            .get(&stats.id)
            .map(|q| q.iter().copied().collect::<Vec<_>>())
            .unwrap_or_default();
          Self::render_container_row(stats, self.rates.get(&stats.id).copied(), series, cx)
        }))
    })
  }

  fn render_container_row(
    stats: &ContainerStats,
    rate: Option<StatsRate>,
    cpu_series: Vec<f64>,
    cx: &Context<'_, Self>,
  ) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let name = if stats.name.is_empty() {
      stats.id.chars().take(12).collect::<String>()
    } else {
      stats.name.clone()
    };
    let value = |text: String| {
      div()
        .text_sm()
        .text_color(colors.secondary_foreground)
        .child(text)
        .into_any_element()
    };
    let dash = || "—".to_string();
    let tooltip_text = sparkline_summary("CPU", &cpu_series, "%");
    let spark = div()
      .id(gpui_kit::SharedString::from(format!("cpu-spark-{}", stats.id)))
      .w(px(48.))
      .h(px(18.))
      .child(crate::ui::components::Sparkline::new(cpu_series, colors.link).max(100.0))
      .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tooltip_text.clone()).build(window, cx))
      .into_any_element();

    h_flex()
      .id(gpui_kit::SharedString::from(format!("container-row-{}", stats.id)))
      .w_full()
      .h(px(32.))
      .pl(px(PAGE_INSET + 46.))
      .pr(px(PAGE_INSET))
      .gap(px(8.))
      .items_center()
      .hover(|el| el.bg(colors.list_hover))
      .on_click({
        let id = stats.id.clone();
        move |_, _, cx| services::open_container(&id, cx)
      })
      .child(
        div()
          .flex_1()
          .min_w_0()
          .text_sm()
          .text_color(colors.foreground)
          .truncate()
          .child(name),
      )
      .child(Self::metric_cells(
        value(rate.map_or_else(dash, |r| format!("{:.1}%", r.cpu_percent))),
        spark,
        value(stats.display_memory()),
        value(rate.map_or_else(dash, |r| format_rate(r.network_bytes_per_sec))),
        value(rate.map_or_else(dash, |r| format_rate(r.disk_bytes_per_sec))),
      ))
  }

  fn render_summary_section(&self, cx: &Context<'_, Self>) -> impl IntoElement {
    let colors = &cx.theme().colors;

    h_flex()
      .w_full()
      .h(px(120.))
      .flex_shrink_0()
      .border_t_1()
      .border_color(colors.border)
      .bg(colors.sidebar)
      .child(
        // Total CPU
        Self::render_summary_card(
          "CPU",
          format!("{:.1}%", self.total_rate().cpu_percent),
          "summary-cpu",
          &self.cpu_history,
          "%",
          colors.link,
          cx,
        ),
      )
      .child(
        // Memory
        Self::render_summary_card(
          "Memory",
          self.stats.display_total_memory(),
          "summary-mem",
          &self.memory_history.iter().map(|&v| v as f64).collect::<Vec<_>>(),
          "B",
          colors.primary,
          cx,
        ),
      )
      .child(
        // Network
        Self::render_summary_card(
          "Network",
          format_rate(self.total_rate().network_bytes_per_sec),
          "summary-net",
          &self.network_history.iter().map(|&v| v as f64).collect::<Vec<_>>(),
          "B/s",
          colors.accent,
          cx,
        ),
      )
      .child(
        // Disk
        Self::render_summary_card(
          "Disk I/O",
          format_rate(self.total_rate().disk_bytes_per_sec),
          "summary-disk",
          &self.disk_history.iter().map(|&v| v as f64).collect::<Vec<_>>(),
          "B/s",
          colors.success,
          cx,
        ),
      )
  }

  fn render_summary_card(
    label: &'static str,
    value: String,
    chart_id: &'static str,
    history: &[f64],
    unit: &'static str,
    color: Hsla,
    cx: &Context<'_, Self>,
  ) -> impl IntoElement {
    let colors = &cx.theme().colors;

    v_flex()
      .flex_1()
      .h_full()
      .p(px(12.))
      .border_r_1()
      .border_color(colors.border)
      .child(
        h_flex()
          .w_full()
          .justify_between()
          .child(div().text_xs().text_color(colors.muted_foreground).child(label))
          .child(
            div()
              .text_sm()
              .font_weight(gpui_kit::FontWeight::SEMIBOLD)
              .text_color(colors.foreground)
              .child(value),
          ),
      )
      .child(Self::render_mini_chart(chart_id, label, history, unit, color))
  }

  fn render_mini_chart(
    chart_id: &'static str,
    label: &'static str,
    history: &[f64],
    unit: &'static str,
    color: Hsla,
  ) -> impl IntoElement {
    let data: Vec<f64> = history.iter().rev().take(60).rev().copied().collect();
    let tooltip_text = sparkline_summary(label, &data, unit);
    div()
      .id(chart_id)
      .flex_1()
      .mt(px(8.))
      .w_full()
      .h_full()
      .child(crate::ui::components::Sparkline::new(data, color))
      .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tooltip_text.clone()).build(window, cx))
  }

  fn render_empty(cx: &Context<'_, Self>) -> gpui_kit::Div {
    empty_state(
      Icon::new(AppIcon::Container),
      "No running containers",
      "Start a container to see its CPU, memory, network and disk usage here.",
      Vec::new(),
      cx,
    )
    .h_auto()
    .py(px(48.))
  }

  /// Collapsible group header styled exactly like the Containers
  /// group: chevron, icon, title, then a muted summary on the right.
  fn group_header(
    id: &'static str,
    icon: AppIcon,
    title: &'static str,
    summary: String,
    expanded: bool,
    cx: &Context<'_, Self>,
    toggle: impl Fn(&mut Self, &mut Context<'_, Self>) + 'static,
  ) -> impl IntoElement {
    let colors = &cx.theme().colors;
    h_flex()
      .id(id)
      .w_full()
      .h(px(36.))
      .px(px(16.))
      .items_center()
      .cursor_pointer()
      .hover(|el| el.bg(colors.list_hover))
      .on_click(cx.listener(move |this, _ev, _window, cx| {
        toggle(this, cx);
        cx.notify();
      }))
      .child(
        h_flex()
          .flex_1()
          .items_center()
          .gap(px(8.))
          .child(
            Icon::new(if expanded {
              AppIcon::ChevronDown
            } else {
              AppIcon::ChevronRight
            })
            .size(px(14.))
            .text_color(colors.muted_foreground),
          )
          .child(Icon::new(icon).size(px(16.)).text_color(colors.foreground))
          .child(
            div()
              .flex_1()
              .text_sm()
              .font_weight(gpui_kit::FontWeight::MEDIUM)
              .text_color(colors.foreground)
              .child(title),
          )
          .child(div().text_sm().text_color(colors.muted_foreground).child(summary)),
      )
  }

  /// Kubernetes signal: pod count by phase + node Ready/NotReady (+
  /// metrics-server CPU/mem when present). Reads the global state the
  /// guarded refresh services populate; multi-context aware because
  /// those services clear + refetch on a context switch.
  fn render_k8s_group(&self, cx: &Context<'_, Self>) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let expanded = self.k8s_expanded;
    let state = self.docker_state.read(cx);

    let running = state.pods.iter().filter(|p| p.phase == PodPhase::Running).count();
    let summary = format!(
      "{} running / {} pods · {} nodes",
      running,
      state.pods.len(),
      state.nodes.len()
    );

    let phase_color = |p: PodPhase| match p {
      PodPhase::Running => colors.success,
      PodPhase::Pending => colors.warning,
      PodPhase::Failed => colors.danger,
      PodPhase::Succeeded | PodPhase::Unknown => colors.muted_foreground,
    };

    // Pods, busiest first, as a CPU/memory table like the containers.
    let mut pods: Vec<_> = state.pods.iter().collect();
    pods.sort_by(|a, b| {
      let ca = state.pod_usage(&a.namespace, &a.name).map_or(0.0, |(c, _)| c);
      let cb = state.pod_usage(&b.namespace, &b.name).map_or(0.0, |(c, _)| c);
      cb.total_cmp(&ca)
    });
    let pod_rows: Vec<AnyElement> = pods
      .iter()
      .map(|p| {
        let usage = state.pod_usage(&p.namespace, &p.name);
        let cpu = usage.map_or_else(
          || "—".to_string(),
          |(m, _)| {
            if m >= 1000.0 {
              format!("{:.2} cores", m / 1000.0)
            } else {
              format!("{m:.0}m")
            }
          },
        );
        let mem = usage.map_or_else(|| "—".to_string(), |(_, b)| bytesize::ByteSize(b).to_string());
        h_flex()
          .id(gpui_kit::SharedString::from(format!("pod-{}-{}", p.namespace, p.name)))
          .w_full()
          .h(px(32.))
          .px(px(16.))
          .pl(px(56.))
          .items_center()
          .gap(px(8.))
          .hover(|el| el.bg(colors.list_hover))
          .child(
            div()
              .size(px(6.))
              .rounded_full()
              .flex_shrink_0()
              .bg(phase_color(p.phase)),
          )
          .child(
            div()
              .flex_1()
              .min_w_0()
              .text_sm()
              .text_color(colors.foreground)
              .text_ellipsis()
              .overflow_hidden()
              .whitespace_nowrap()
              .child(format!("{}/{}", p.namespace, p.name)),
          )
          .child(
            div()
              .flex_shrink_0()
              .w(px(96.))
              .text_sm()
              .text_color(phase_color(p.phase))
              .text_right()
              .child(p.phase.to_string()),
          )
          .child(
            div()
              .flex_shrink_0()
              .w(px(96.))
              .text_sm()
              .text_color(colors.secondary_foreground)
              .text_right()
              .child(cpu),
          )
          .child(
            div()
              .flex_shrink_0()
              .w(px(110.))
              .text_sm()
              .text_color(colors.secondary_foreground)
              .text_right()
              .child(mem),
          )
          .into_any_element()
      })
      .collect();

    // Nodes: Ready/NotReady + node-level usage from metrics-server.
    let node_rows: Vec<AnyElement> =
      state
        .nodes
        .iter()
        .map(|n| {
          let ok = n.status == "Ready";
          let (cpu, mem) = state.node_usage(&n.name).cloned().unwrap_or_default();
          h_flex()
            .w_full()
            .h(px(32.))
            .px(px(16.))
            .pl(px(56.))
            .items_center()
            .gap(px(8.))
            .child(div().size(px(6.)).rounded_full().flex_shrink_0().bg(if ok {
              colors.success
            } else {
              colors.danger
            }))
            .child(
              div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(colors.foreground)
                .text_ellipsis()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(n.name.clone()),
            )
            .child(
              div()
                .flex_shrink_0()
                .w(px(96.))
                .text_sm()
                .text_color(if ok { colors.success } else { colors.danger })
                .text_right()
                .child(n.status.clone()),
            )
            .child(
              div()
                .flex_shrink_0()
                .w(px(96.))
                .text_sm()
                .text_color(colors.secondary_foreground)
                .text_right()
                .child(fmt_cpu_raw(&cpu)),
            )
            .child(
              div()
                .flex_shrink_0()
                .w(px(110.))
                .text_sm()
                .text_color(colors.secondary_foreground)
                .text_right()
                .child(fmt_mem_raw(&mem)),
            )
            .into_any_element()
        })
        .collect();

    // Column header aligned to the pod/node rows (same paddings and
    // fixed column widths). Doubles as the section label.
    let col = |w: f32, label: &'static str| {
      div()
        .flex_shrink_0()
        .w(px(w))
        .text_xs()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(colors.muted_foreground)
        .text_right()
        .child(label)
    };
    let cols_header = |title: &'static str| {
      h_flex()
        .w_full()
        .px(px(16.))
        .pl(px(56.))
        .py(px(6.))
        .gap(px(8.))
        .items_center()
        .child(div().size(px(6.)).flex_shrink_0())
        .child(
          div()
            .flex_1()
            .min_w_0()
            .text_xs()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(colors.muted_foreground)
            .child(title),
        )
        .child(col(96., "Status"))
        .child(col(96., "CPU"))
        .child(col(110., "Memory"))
    };

    v_flex()
      .w_full()
      .child(Self::group_header(
        "k8s-group",
        AppIcon::Pod,
        "Kubernetes",
        summary,
        expanded,
        cx,
        |this, _cx| this.k8s_expanded = !this.k8s_expanded,
      ))
      .when(expanded, |el| {
        el.child(
          v_flex()
            .w_full()
            .child(cols_header("Pods"))
            .children(pod_rows)
            .child(cols_header("Nodes"))
            .children(node_rows),
        )
      })
  }

  /// Colima / machine signal: VM status + sizing for every machine.
  fn render_machines_group(&self, cx: &Context<'_, Self>) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let expanded = self.machines_expanded;
    let state = self.docker_state.read(cx);
    let machines = state.machines.clone();
    let running = machines.iter().filter(|m| m.is_running()).count();
    let summary = format!("{} running · {} total", running, machines.len());

    let rows: Vec<AnyElement> = machines
      .iter()
      .map(|m| {
        let up = m.is_running();
        h_flex()
          .w_full()
          .h(px(30.))
          .px(px(16.))
          .pl(px(56.))
          .items_center()
          .gap(px(8.))
          .child(div().size(px(6.)).rounded_full().flex_shrink_0().bg(if up {
            colors.success
          } else {
            colors.muted_foreground
          }))
          .child(
            div()
              .flex_1()
              .min_w_0()
              .text_sm()
              .text_color(colors.foreground)
              .text_ellipsis()
              .overflow_hidden()
              .whitespace_nowrap()
              .child(m.name().to_string()),
          )
          .child(
            div()
              .flex_shrink_0()
              .text_xs()
              .text_color(if up { colors.success } else { colors.muted_foreground })
              .child(m.status_display()),
          )
          .child(
            div()
              .flex_shrink_0()
              .w(px(160.))
              .text_xs()
              .text_color(colors.muted_foreground)
              .text_right()
              .child(format!("{} CPU · {}", m.cpus(), m.display_memory())),
          )
          .into_any_element()
      })
      .collect();

    v_flex()
      .w_full()
      .child(Self::group_header(
        "machines-group",
        AppIcon::Machine,
        "Machines",
        summary,
        expanded,
        cx,
        |this, _cx| this.machines_expanded = !this.machines_expanded,
      ))
      .when(expanded, |el| el.child(v_flex().w_full().children(rows)))
  }
}

/// One-line tooltip body for a sparkline: "CPU last 12.3% (min 0 / max
/// 80 / avg 14)". `unit` is appended after each numeric value (e.g.
/// "%"). `series` is allowed to be empty — returns "<label> no data".
fn sparkline_summary(label: &str, series: &[f64], unit: &str) -> String {
  if series.is_empty() {
    return format!("{label} no data");
  }
  let last = *series.last().unwrap();
  let min = series.iter().copied().fold(f64::INFINITY, f64::min);
  let max = series.iter().copied().fold(f64::NEG_INFINITY, f64::max);
  #[allow(clippy::cast_precision_loss)]
  let avg = series.iter().sum::<f64>() / series.len() as f64;
  format!("{label} last {last:.1}{unit} (min {min:.1}{unit} / max {max:.1}{unit} / avg {avg:.1}{unit})")
}

/// Format a raw Kubernetes CPU quantity (`150m`, `2297905584n`, `1`)
/// into a compact human string.
fn fmt_cpu_raw(s: &str) -> String {
  let s = s.trim();
  if s.is_empty() {
    return "—".to_string();
  }
  let millicores = if let Some(v) = s.strip_suffix('n') {
    v.parse::<f64>().unwrap_or(0.0) / 1_000_000.0
  } else if let Some(v) = s.strip_suffix('u') {
    v.parse::<f64>().unwrap_or(0.0) / 1_000.0
  } else if let Some(v) = s.strip_suffix('m') {
    v.parse::<f64>().unwrap_or(0.0)
  } else {
    s.parse::<f64>().unwrap_or(0.0) * 1_000.0
  };
  if millicores >= 1000.0 {
    format!("{:.2} cores", millicores / 1000.0)
  } else {
    format!("{millicores:.0}m")
  }
}

/// Format a raw Kubernetes memory quantity (`7124364Ki`, `512Mi`) using
/// `format_bytes`.
fn fmt_mem_raw(s: &str) -> String {
  let s = s.trim();
  if s.is_empty() {
    return "—".to_string();
  }
  let pairs: [(&str, u64); 10] = [
    ("Ki", 1 << 10),
    ("Mi", 1 << 20),
    ("Gi", 1 << 30),
    ("Ti", 1 << 40),
    ("Pi", 1 << 50),
    ("k", 1_000),
    ("M", 1_000_000),
    ("G", 1_000_000_000),
    ("T", 1_000_000_000_000),
    ("P", 1_000_000_000_000_000),
  ];
  for (suffix, mult) in pairs {
    if let Some(v) = s.strip_suffix(suffix) {
      return format_bytes(v.trim().parse::<u64>().unwrap_or(0).saturating_mul(mult));
    }
  }
  format_bytes(s.parse::<u64>().unwrap_or(0))
}

impl Render for ActivityMonitorView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let has_containers = !self.stats.container_stats.is_empty();
    let settings = settings_state(cx).read(cx).settings.clone();
    let show_k8s = settings.kubernetes_enabled;
    let show_machines = settings.colima_enabled;

    let (mut running, mut paused, mut stopped) = (0_usize, 0_usize, 0_usize);
    for c in &self.docker_state.read(cx).containers {
      if c.state.is_running() {
        running += 1;
      } else if c.state.is_paused() {
        paused += 1;
      } else {
        stopped += 1;
      }
    }
    let mut subtitle = format!("{running} running");
    if paused > 0 {
      let _ = write!(subtitle, " · {paused} paused");
    }
    if stopped > 0 {
      let _ = write!(subtitle, " · {stopped} stopped");
    }

    let containers_section = if self.is_loading {
      render_loading("stats", cx).into_any_element()
    } else if has_containers {
      self.render_container_group(cx).into_any_element()
    } else {
      Self::render_empty(cx).into_any_element()
    };

    v_flex()
      .size_full()
      .bg(colors.background)
      .child(PageHeader::new("Activity Monitor").subtitle(subtitle))
      .child(
        div()
          .id("activity-scroll")
          .flex_1()
          .min_h(px(0.))
          .overflow_y_scrollbar()
          .child(containers_section)
          .when(show_k8s, |el| el.child(self.render_k8s_group(cx)))
          .when(show_machines, |el| el.child(self.render_machines_group(cx))),
      )
      .child(self.render_summary_section(cx))
  }
}
