use gpui_kit::component::{
  Disableable, Icon, IconName, Sizable,
  button::{Button, ButtonVariants},
  h_flex,
  scroll::ScrollableElement,
  switch::Switch,
  theme::ActiveTheme,
  v_flex,
};
use gpui_kit::{AnyElement, App, Context, Render, Styled, Window, div, prelude::*, px};

use crate::assets::AppIcon;
use crate::docker::{DiskUsageSummary, PruneResult};
use crate::services;
use crate::state::{GlobalDockerState, StateChanged, settings_state};
use crate::ui::components::{PAGE_INSET, PageHeader, setting_group, setting_row, toolbar_button};
use crate::ui::destructive::{Prompt, confirm};

fn bytes(n: i64) -> String {
  bytesize::ByteSize(u64::try_from(n).unwrap_or(0)).to_string()
}

/// Options for prune operation
#[derive(Debug, Clone, Default)]
pub struct PruneOptions {
  // Docker options
  pub prune_containers: bool,
  pub prune_images: bool,
  pub prune_volumes: bool,
  pub prune_networks: bool,
  pub prune_build_cache: bool,
  pub build_cache_all: bool,
  pub images_dangling_only: bool,
  // Kubernetes options
  pub prune_k8s_pods: bool,
  pub prune_k8s_pods_all: bool, // If true, delete all pods; if false, only completed/failed
  pub prune_k8s_deployments: bool,
  pub prune_k8s_services: bool,
}

impl PruneOptions {
  fn prompt(&self) -> Prompt {
    let all_pods = self.prune_k8s_pods && self.prune_k8s_pods_all;
    let targets: Vec<&str> = [
      (self.prune_containers, "stopped containers"),
      (self.prune_images && self.images_dangling_only, "untagged images"),
      (self.prune_images && !self.images_dangling_only, "all unused images"),
      (self.prune_volumes, "unused volumes and their data"),
      (self.prune_networks, "unused networks"),
      (self.prune_build_cache, "build cache"),
      (all_pods, "all pods"),
      (self.prune_k8s_pods && !all_pods, "finished pods"),
      (self.prune_k8s_deployments, "deployments"),
      (self.prune_k8s_services, "services"),
    ]
    .into_iter()
    .filter_map(|(selected, name)| selected.then_some(name))
    .collect();
    Prompt {
      title: "Prune unused resources?".into(),
      consequence: format!("Permanently removes {}.", targets.join(", ")),
      action: "Prune",
    }
  }

  pub fn is_empty(&self) -> bool {
    !self.prune_containers
      && !self.prune_images
      && !self.prune_volumes
      && !self.prune_networks
      && !self.prune_build_cache
      && !self.prune_k8s_pods
      && !self.prune_k8s_deployments
      && !self.prune_k8s_services
  }
}

/// Result display for prune operations
#[derive(Debug, Clone, Default)]
pub struct PruneResultDisplay {
  pub result: Option<PruneResult>,
  pub is_loading: bool,
  pub error: Option<String>,
}

/// First-class Prune view: pick what to clean up, run it, see the
/// result inline. Same options + service path as the old modal, just
/// reframed as a compact scrollable sidebar view.
pub struct PruneView {
  options: PruneOptions,
  result_display: PruneResultDisplay,
  disk_usage: Option<DiskUsageSummary>,
}

impl PruneView {
  pub fn new(cx: &mut Context<'_, Self>) -> Self {
    let view = Self {
      options: PruneOptions::default(),
      result_display: PruneResultDisplay::default(),
      disk_usage: None,
    };
    // Built at app start, usually before Docker connects; refresh once the
    // resource lists land and after anything that changes disk usage.
    if let Some(state) = cx.try_global::<GlobalDockerState>().map(|g| g.0.clone()) {
      cx.subscribe(&state, |_this, _state, event: &StateChanged, cx| {
        if matches!(
          event,
          StateChanged::ContainersUpdated | StateChanged::ImagesUpdated | StateChanged::VolumesUpdated
        ) {
          Self::refresh_disk_usage(cx);
        }
      })
      .detach();
    }
    Self::refresh_disk_usage(cx);
    view
  }

  fn refresh_disk_usage(cx: &mut Context<'_, Self>) {
    // Skip when the global Tokio runtime hasn't been initialised yet
    // (gpui_kit::test cases that build the view without the service layer).
    let Some(tokio_handle) = services::Tokio::try_runtime_handle() else {
      tracing::debug!("prune: skipping disk-usage refresh — Tokio not initialised");
      return;
    };
    let client = services::docker_client();
    cx.spawn(async move |this, cx| {
      let usage = cx
        .background_executor()
        .spawn(async move {
          tokio_handle.block_on(async {
            let guard = client.read().await;
            match guard.as_ref() {
              Some(c) => c.get_disk_usage().await.ok(),
              None => None,
            }
          })
        })
        .await;

      let _ = this.update(cx, |this, cx| {
        if let Some(u) = usage {
          this.disk_usage = Some(u);
          cx.notify();
        }
      });
    })
    .detach();
  }

  pub fn get_options(&self) -> PruneOptions {
    self.options.clone()
  }

  pub fn set_result(&mut self, result: PruneResult) {
    self.result_display.result = Some(result);
    self.result_display.is_loading = false;
    self.result_display.error = None;
  }

  pub fn set_error(&mut self, error: String) {
    self.result_display.error = Some(error);
    self.result_display.is_loading = false;
  }

  pub fn set_loading(&mut self, loading: bool) {
    self.result_display.is_loading = loading;
    if loading {
      self.result_display.result = None;
      self.result_display.error = None;
    }
  }

  fn render_disk_usage(u: &DiskUsageSummary, cx: &App) -> gpui_kit::Div {
    let colors = cx.theme().colors;
    let tile = |label: &'static str, count: usize, size: i64, reclaimable: i64| {
      v_flex()
        .flex_1()
        .min_w_0()
        .p(px(14.))
        .gap(px(4.))
        .rounded(px(10.))
        .border_1()
        .border_color(colors.border)
        .bg(colors.sidebar.opacity(0.5))
        .child(div().text_xs().text_color(colors.muted_foreground).child(label))
        .child(
          div()
            .text_lg()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(if reclaimable > 0 {
              colors.foreground
            } else {
              colors.muted_foreground
            })
            .child(bytes(reclaimable)),
        )
        .child(
          div()
            .text_xs()
            .text_color(colors.muted_foreground)
            .child(format!("reclaimable of {} · {count} total", bytes(size))),
        )
    };
    h_flex()
      .w_full()
      .gap(px(12.))
      .child(tile("Images", u.images_count, u.images_size, u.images_reclaimable))
      .child(tile(
        "Containers",
        u.containers_count,
        u.containers_size,
        u.containers_reclaimable,
      ))
      .child(tile("Volumes", u.volumes_count, u.volumes_size, u.volumes_reclaimable))
      .child(tile(
        "Build cache",
        u.build_cache_count,
        u.build_cache_size,
        u.build_cache_reclaimable,
      ))
  }

  /// Estimated bytes the current selection would free, when known.
  fn selected_reclaimable(&self) -> Option<i64> {
    let u = self.disk_usage.as_ref()?;
    let o = &self.options;
    let mut total = 0;
    if o.prune_containers {
      total += u.containers_reclaimable;
    }
    if o.prune_images {
      total += u.images_reclaimable;
    }
    if o.prune_volumes {
      total += u.volumes_reclaimable;
    }
    if o.prune_build_cache {
      total += u.build_cache_reclaimable;
    }
    Some(total)
  }

  fn render_result(&self, cx: &Context<'_, Self>) -> Option<gpui_kit::Div> {
    let colors = cx.theme().colors;
    let display = &self.result_display;

    let el = if display.is_loading {
      div()
        .w_full()
        .py(px(8.))
        .child(div().text_sm().text_color(colors.link).child("Pruning..."))
    } else if let Some(error) = &display.error {
      div()
        .w_full()
        .p(px(12.))
        .rounded(px(6.))
        .bg(colors.danger.opacity(0.1))
        .child(
          div()
            .text_sm()
            .text_color(colors.danger)
            .child(format!("Error: {error}")),
        )
    } else if let Some(result) = &display.result {
      let mut parts: Vec<String> = Vec::new();
      if !result.containers_deleted.is_empty() {
        parts.push(format!("{} containers", result.containers_deleted.len()));
      }
      if !result.images_deleted.is_empty() {
        parts.push(format!("{} images", result.images_deleted.len()));
      }
      if !result.volumes_deleted.is_empty() {
        parts.push(format!("{} volumes", result.volumes_deleted.len()));
      }
      if !result.networks_deleted.is_empty() {
        parts.push(format!("{} networks", result.networks_deleted.len()));
      }
      if !result.build_cache_deleted.is_empty() {
        parts.push(format!("{} build cache", result.build_cache_deleted.len()));
      }
      if !result.pods_deleted.is_empty() {
        parts.push(format!("{} pods", result.pods_deleted.len()));
      }
      if !result.deployments_deleted.is_empty() {
        parts.push(format!("{} deployments", result.deployments_deleted.len()));
      }
      if !result.services_deleted.is_empty() {
        parts.push(format!("{} services", result.services_deleted.len()));
      }
      let summary = if result.is_empty() {
        "Nothing to prune".to_string()
      } else {
        format!(
          "Removed {} · {} reclaimed",
          parts.join(", "),
          result.display_space_reclaimed()
        )
      };
      v_flex()
        .w_full()
        .p(px(12.))
        .gap(px(4.))
        .rounded(px(6.))
        .bg(colors.sidebar)
        .child(
          div()
            .text_sm()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(colors.success)
            .child("Prune completed"),
        )
        .child(div().text_sm().text_color(colors.secondary_foreground).child(summary))
    } else {
      return None;
    };
    Some(el)
  }
}

impl Render for PruneView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let colors = cx.theme().colors;
    let o = self.options.clone();
    let can_prune = !o.is_empty() && !self.result_display.is_loading;
    let is_loading = self.result_display.is_loading;
    let kubernetes_enabled = settings_state(cx).read(cx).settings.kubernetes_enabled;
    let usage = self.disk_usage.clone();
    let reclaim = |pick: fn(&DiskUsageSummary) -> i64| usage.as_ref().map(pick).filter(|n| *n > 0).map(bytes);

    let toggle = |id: &'static str, checked: bool, apply: fn(&mut PruneOptions, bool), cx: &mut Context<'_, Self>| {
      Switch::new(id)
        .checked(checked)
        .on_click(cx.listener(move |this, c: &bool, _w, cx| {
          apply(&mut this.options, *c);
          cx.notify();
        }))
    };
    let describe = |base: &'static str, size: Option<String>| -> String {
      match size {
        Some(size) => format!("{base} · {size} reclaimable"),
        None => base.to_string(),
      }
    };
    let warn = |text: &'static str| -> AnyElement {
      h_flex()
        .w_full()
        .pb(px(10.))
        .gap(px(6.))
        .items_center()
        .text_xs()
        .text_color(colors.danger)
        .child(Icon::new(IconName::TriangleAlert).size(px(12.)))
        .child(text)
        .into_any_element()
    };
    let nested = |row: gpui_kit::Div| -> AnyElement { div().pl(px(20.)).child(row).into_any_element() };

    let mut docker_rows: Vec<AnyElement> = vec![
      setting_row(
        "Stopped containers",
        Some(&describe(
          "Remove every container that is not running",
          reclaim(|u| u.containers_reclaimable),
        )),
        toggle("containers", o.prune_containers, |o, c| o.prune_containers = c, cx),
        cx,
      )
      .into_any_element(),
      setting_row(
        "Unused images",
        Some(&describe(
          "Remove images no container uses",
          reclaim(|u| u.images_reclaimable),
        )),
        toggle("images", o.prune_images, |o, c| o.prune_images = c, cx),
        cx,
      )
      .into_any_element(),
    ];
    if o.prune_images {
      docker_rows.push(nested(setting_row(
        "Only dangling images",
        Some("Keep tagged images, remove untagged layers only"),
        toggle(
          "dangling-only",
          o.images_dangling_only,
          |o, c| o.images_dangling_only = c,
          cx,
        ),
        cx,
      )));
    }
    docker_rows.push(
      setting_row(
        "Unused volumes",
        Some(&describe(
          "Remove volumes no container mounts",
          reclaim(|u| u.volumes_reclaimable),
        )),
        toggle("volumes", o.prune_volumes, |o, c| o.prune_volumes = c, cx),
        cx,
      )
      .into_any_element(),
    );
    if o.prune_volumes {
      docker_rows.push(warn("Removing volumes permanently deletes the data stored in them."));
    }
    docker_rows.push(
      setting_row(
        "Unused networks",
        Some("Remove user-defined networks with no attached containers"),
        toggle("networks", o.prune_networks, |o, c| o.prune_networks = c, cx),
        cx,
      )
      .into_any_element(),
    );
    docker_rows.push(
      setting_row(
        "Build cache",
        Some(&describe(
          "Remove dangling BuildKit cache",
          reclaim(|u| u.build_cache_reclaimable),
        )),
        toggle(
          "build-cache",
          o.prune_build_cache,
          |o, c| {
            o.prune_build_cache = c;
            if !c {
              o.build_cache_all = false;
            }
          },
          cx,
        ),
        cx,
      )
      .into_any_element(),
    );
    if o.prune_build_cache {
      docker_rows.push(nested(setting_row(
        "Include in-use cache",
        Some("Remove all build cache, forcing full rebuilds"),
        toggle("build-cache-all", o.build_cache_all, |o, c| o.build_cache_all = c, cx),
        cx,
      )));
    }

    let k8s_group = kubernetes_enabled.then(|| {
      let mut rows: Vec<AnyElement> = vec![
        setting_row(
          "Finished pods",
          Some("Remove completed and failed pods in the selected namespace"),
          toggle(
            "k8s-pods",
            o.prune_k8s_pods,
            |o, c| {
              o.prune_k8s_pods = c;
              if !c {
                o.prune_k8s_pods_all = false;
              }
            },
            cx,
          ),
          cx,
        )
        .into_any_element(),
      ];
      if o.prune_k8s_pods {
        rows.push(nested(setting_row(
          "Include running pods",
          Some("Delete every pod, including running workloads"),
          toggle(
            "k8s-pods-all",
            o.prune_k8s_pods_all,
            |o, c| o.prune_k8s_pods_all = c,
            cx,
          ),
          cx,
        )));
        if o.prune_k8s_pods_all {
          rows.push(warn("This deletes all pods, including running workloads."));
        }
      }
      rows.push(
        setting_row(
          "Deployments",
          Some("Remove all deployments and their pods"),
          toggle(
            "k8s-deployments",
            o.prune_k8s_deployments,
            |o, c| o.prune_k8s_deployments = c,
            cx,
          ),
          cx,
        )
        .into_any_element(),
      );
      if o.prune_k8s_deployments {
        rows.push(warn("Deleting deployments also deletes their pods."));
      }
      rows.push(
        setting_row(
          "Services",
          Some("Remove all services"),
          toggle(
            "k8s-services",
            o.prune_k8s_services,
            |o, c| o.prune_k8s_services = c,
            cx,
          ),
          cx,
        )
        .into_any_element(),
      );
      setting_group("Kubernetes", rows, cx)
    });

    let prune_label = if is_loading {
      "Pruning…".to_string()
    } else {
      match self.selected_reclaimable() {
        Some(n) if n > 0 => format!("Prune {}", bytes(n)),
        _ => "Prune".to_string(),
      }
    };

    let header = PageHeader::new("Prune")
      .subtitle("Free disk space by removing resources nothing is using")
      .action(
        toolbar_button(
          "prune-refresh",
          Icon::new(AppIcon::Refresh),
          "Refresh disk usage",
          false,
        )
        .on_click(cx.listener(|_this, _ev, _window, cx| Self::refresh_disk_usage(cx))),
      )
      .action(
        Button::new("prune-run")
          .label(prune_label)
          .danger()
          .small()
          .loading(is_loading)
          .disabled(!can_prune)
          .on_click(cx.listener(|this, _ev, window, cx| {
            let options = this.get_options();
            if options.is_empty() || this.result_display.is_loading {
              return;
            }
            let view = cx.entity();
            confirm(options.prompt(), window, cx, move |_, cx| {
              services::prune_docker(view.clone(), &options, cx);
            });
          })),
      );

    v_flex().size_full().bg(colors.background).child(header).child(
      div()
        .id("prune-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .child(
          v_flex()
            .w_full()
            .px(px(PAGE_INSET))
            .py(px(16.))
            .gap(px(24.))
            .when_some(usage.as_ref(), |el, u| el.child(Self::render_disk_usage(u, cx)))
            .children(self.render_result(cx))
            .child(setting_group("Docker", docker_rows, cx))
            .children(k8s_group),
        ),
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn test_prune_options_default() {
    let options = PruneOptions::default();
    assert!(!options.prune_containers);
    assert!(!options.prune_images);
    assert!(!options.prune_volumes);
    assert!(!options.prune_networks);
    assert!(!options.images_dangling_only);
    assert!(!options.prune_k8s_pods);
    assert!(!options.prune_k8s_pods_all);
    assert!(!options.prune_k8s_deployments);
    assert!(!options.prune_k8s_services);
  }

  #[test]
  fn test_prune_options_is_empty() {
    let empty = PruneOptions::default();
    assert!(empty.is_empty());

    let with_containers = PruneOptions {
      prune_containers: true,
      ..Default::default()
    };
    assert!(!with_containers.is_empty());

    let with_images = PruneOptions {
      prune_images: true,
      ..Default::default()
    };
    assert!(!with_images.is_empty());

    let with_volumes = PruneOptions {
      prune_volumes: true,
      ..Default::default()
    };
    assert!(!with_volumes.is_empty());

    let with_networks = PruneOptions {
      prune_networks: true,
      ..Default::default()
    };
    assert!(!with_networks.is_empty());

    let with_k8s_pods = PruneOptions {
      prune_k8s_pods: true,
      ..Default::default()
    };
    assert!(!with_k8s_pods.is_empty());

    let with_k8s_deployments = PruneOptions {
      prune_k8s_deployments: true,
      ..Default::default()
    };
    assert!(!with_k8s_deployments.is_empty());

    let with_k8s_services = PruneOptions {
      prune_k8s_services: true,
      ..Default::default()
    };
    assert!(!with_k8s_services.is_empty());
  }

  #[test]
  fn test_prune_options_multiple_selections() {
    let options = PruneOptions {
      prune_containers: true,
      prune_images: true,
      prune_networks: true,
      images_dangling_only: true,
      ..Default::default()
    };
    assert!(!options.is_empty());
    assert!(options.prune_containers);
    assert!(options.prune_images);
    assert!(options.prune_networks);
    assert!(options.images_dangling_only);
    assert!(!options.prune_volumes);
  }

  #[test]
  fn test_prune_result_display_default() {
    let display = PruneResultDisplay::default();
    assert!(display.result.is_none());
    assert!(!display.is_loading);
    assert!(display.error.is_none());
  }

  #[gpui_kit::test]
  fn test_prune_view_creation(cx: &mut gpui_kit::TestAppContext) {
    let view = cx.new(PruneView::new);

    view.read_with(cx, |view, _| {
      let options = view.get_options();
      assert!(options.is_empty());
      assert!(!view.result_display.is_loading);
      assert!(view.result_display.result.is_none());
      assert!(view.result_display.error.is_none());
    });
  }

  #[gpui_kit::test]
  fn test_prune_view_set_loading(cx: &mut gpui_kit::TestAppContext) {
    let view = cx.new(PruneView::new);

    view.update(cx, |view, _| {
      view.set_loading(true);
    });
    view.read_with(cx, |view, _| {
      assert!(view.result_display.is_loading);
      assert!(view.result_display.result.is_none());
      assert!(view.result_display.error.is_none());
    });

    view.update(cx, |view, _| {
      view.set_loading(false);
    });
    view.read_with(cx, |view, _| {
      assert!(!view.result_display.is_loading);
    });
  }

  #[gpui_kit::test]
  fn test_prune_view_set_result(cx: &mut gpui_kit::TestAppContext) {
    let view = cx.new(PruneView::new);

    let result = PruneResult {
      containers_deleted: vec!["container1".to_string()],
      images_deleted: vec!["image1".to_string(), "image2".to_string()],
      space_reclaimed: 1024 * 1024 * 100,
      ..Default::default()
    };

    view.update(cx, |view, _| {
      view.set_result(result.clone());
    });

    view.read_with(cx, |view, _| {
      assert!(!view.result_display.is_loading);
      assert!(view.result_display.error.is_none());
      let stored = view.result_display.result.as_ref().unwrap();
      assert_eq!(stored.containers_deleted.len(), 1);
      assert_eq!(stored.images_deleted.len(), 2);
      assert_eq!(stored.space_reclaimed, 1024 * 1024 * 100);
    });
  }

  #[gpui_kit::test]
  fn test_prune_view_set_error(cx: &mut gpui_kit::TestAppContext) {
    let view = cx.new(PruneView::new);

    view.update(cx, |view, _| {
      view.set_loading(true);
    });
    view.update(cx, |view, _| {
      view.set_error("Connection refused".to_string());
    });

    view.read_with(cx, |view, _| {
      assert!(!view.result_display.is_loading);
      assert!(view.result_display.result.is_none());
      assert_eq!(view.result_display.error, Some("Connection refused".to_string()));
    });
  }

  #[gpui_kit::test]
  fn test_prune_view_options_mutation(cx: &mut gpui_kit::TestAppContext) {
    let view = cx.new(PruneView::new);

    view.update(cx, |view, _| {
      view.options.prune_containers = true;
      view.options.prune_images = true;
      view.options.images_dangling_only = true;
    });

    view.read_with(cx, |view, _| {
      let options = view.get_options();
      assert!(!options.is_empty());
      assert!(options.prune_containers);
      assert!(options.prune_images);
      assert!(options.images_dangling_only);
      assert!(!options.prune_volumes);
      assert!(!options.prune_networks);
    });
  }

  #[gpui_kit::test]
  fn test_prune_view_loading_clears_previous_state(cx: &mut gpui_kit::TestAppContext) {
    let view = cx.new(PruneView::new);

    view.update(cx, |view, _| {
      view.set_error("Previous error".to_string());
    });
    view.update(cx, |view, _| {
      view.set_loading(true);
    });

    view.read_with(cx, |view, _| {
      assert!(view.result_display.is_loading);
      assert!(view.result_display.error.is_none());
      assert!(view.result_display.result.is_none());
    });
  }
}
