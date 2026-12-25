use gpui_kit::component::{
  Icon, IconName, WindowExt,
  button::{Button, ButtonVariants},
  dialog::DialogFooter,
  h_flex,
  notification::NotificationType,
  scroll::ScrollableElement,
  sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem},
  theme::{ActiveTheme, Theme},
  v_flex,
};
use gpui_kit::{
  App, Context, Entity, FocusHandle, Focusable, Render, SharedString, Styled, Window, div, prelude::*, px, rems,
};

use crate::ui::components::spinning_loader;

use crate::keybindings::{
  DeleteSelected, FocusSearch, GoToActivityMonitor, GoToCompose, GoToContainers, GoToDeployments, GoToImages,
  GoToMachines, GoToNetworks, GoToPods, GoToServices, GoToSettings, GoToVolumes, InspectSelected, NewResource,
  OpenCommandPalette, OpenTerminal, Refresh, RestartSelected, ShowKeyboardShortcuts, StartSelected, StopSelected,
  ViewLogs,
};

use crate::assets::AppIcon;
use crate::services::{DispatcherEvent, dispatcher, task_manager};
use crate::state::{CurrentView, DetailTab, DockerState, ObjectRef, Selection, StateChanged, docker_state};
use crate::ui::activity::ActivityMonitorView;
use crate::ui::command_palette::{CommandPalette, CommandPaletteEvent, PaletteAction};
use crate::ui::dashboard::DashboardView;
use crate::ui::destructive::Destructive;
use crate::ui::dialogs;
use crate::ui::docker::DockerPage;
use crate::ui::global_search::{GlobalSearch, GlobalSearchEvent};
use crate::ui::k8s::{ClusterGroup, GroupTab};
use crate::ui::machines::MachinesView;
use crate::ui::models::ModelsView;
use crate::ui::prune::PruneView;
use crate::ui::resource::ResourceScreen;
use crate::ui::settings::SettingsView;
use crate::ui::setup_dialog::SetupDialog;
use dockside_core::colima::MachineId;
use dockside_core::docker::{ComposeProject, ContainerInfo, ImageInfo, NetworkInfo, VolumeInfo};
use dockside_core::kubernetes::{
  ConfigMapInfo, CronJobInfo, DaemonSetInfo, DeploymentInfo, EventInfo, IngressInfo, JobInfo, K8sKind, KubeContextInfo,
  NamespaceInfo, NodeInfo, PodInfo, PvcInfo, SecretInfo, ServiceInfo, StatefulSetInfo,
};

/// Relative to the font size, so labels keep fitting when the UI is zoomed.
const SIDEBAR_WIDTH: f32 = 14.;

/// Main application - only handles layout and view switching
pub struct DocksideApp {
  docker_state: Entity<DockerState>,
  machines_view: Entity<MachinesView>,
  prune_view: Entity<PruneView>,
  containers_view: Entity<DockerPage<ContainerInfo>>,
  compose_view: Entity<DockerPage<ComposeProject>>,
  volumes_view: Entity<DockerPage<VolumeInfo>>,
  images_view: Entity<DockerPage<ImageInfo>>,
  networks_view: Entity<DockerPage<NetworkInfo>>,
  activity_view: Entity<ActivityMonitorView>,
  settings_view: Entity<SettingsView>,
  models_view: Entity<ModelsView>,
  cluster_view: Entity<ClusterGroup>,
  clusters_view: Entity<ClusterGroup>,
  dashboard_view: Entity<DashboardView>,
  workloads: Entity<ClusterGroup>,
  networking: Entity<ClusterGroup>,
  config: Entity<ClusterGroup>,
  storage: Entity<ClusterGroup>,
  // Centralized notification handling - prevents duplicate notifications on view switch
  pending_notifications: Vec<(NotificationType, String)>,
  // Focus handle for keyboard shortcuts
  focus_handle: FocusHandle,
  // Show keyboard shortcuts overlay
  show_shortcuts_overlay: bool,
  // Command palette
  command_palette: Option<Entity<CommandPalette>>,
  // Global search
  global_search: Option<Entity<GlobalSearch>>,
  // Pending action from command palette (processed in render to have access to window)
  pending_palette_action: Option<PaletteAction>,
  /// The first load has finished. Later ones are retries.
  has_loaded: bool,
}

impl Focusable for DocksideApp {
  fn focus_handle(&self, _cx: &App) -> FocusHandle {
    self.focus_handle.clone()
  }
}

impl DocksideApp {
  pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    // Theme is already applied in main.rs from saved settings - no need to force dark mode here

    let focus_handle = cx.focus_handle();
    let docker_state = docker_state(cx);

    // Subscribe to state changes for re-rendering on view changes
    cx.subscribe(&docker_state, |this, state, event: &StateChanged, cx| {
      // The first load has finished and no engine answered.
      if matches!(event, StateChanged::Loading)
        && !std::mem::replace(&mut this.has_loaded, true)
        && state.read(cx).docker_info.is_none()
        && !crate::services::is_demo()
      {
        this.pending_palette_action = Some(PaletteAction::ShowSetup);
      }
      if matches!(event, StateChanged::ViewChanged | StateChanged::Loading) {
        cx.notify();
      }
    })
    .detach();

    // Observe theme changes to re-render when theme is switched
    cx.observe_global::<Theme>(|_this, cx| {
      cx.notify();
    })
    .detach();

    // Subscribe to dispatcher events for centralized notification handling
    let disp = dispatcher(cx);
    cx.subscribe(&disp, |this, _disp, event: &DispatcherEvent, cx| {
      match event {
        DispatcherEvent::TaskCompleted { .. }
          if !crate::state::settings_state(cx).read(cx).settings.show_notifications => {}
        DispatcherEvent::TaskCompleted { message, .. } => {
          this
            .pending_notifications
            .push((NotificationType::Success, message.clone()));
        }
        DispatcherEvent::TaskFailed { error, .. } => {
          this
            .pending_notifications
            .push((NotificationType::Error, error.clone()));
        }
      }
      cx.notify();
    })
    .detach();

    // Create self-contained views
    let machines_view = cx.new(|cx| MachinesView::new(window, cx));
    let prune_view = cx.new(PruneView::new);
    let containers_view = cx.new(|cx| DockerPage::new("Containers", window, cx));
    let compose_view = cx.new(|cx| DockerPage::new("Compose", window, cx));
    let volumes_view = cx.new(|cx| DockerPage::new("Volumes", window, cx));
    let images_view = cx.new(|cx| DockerPage::new("Images", window, cx));
    let networks_view = cx.new(|cx| DockerPage::new("Networks", window, cx));
    let activity_view = cx.new(|cx| ActivityMonitorView::new(window, cx));
    let settings_view = cx.new(SettingsView::new);
    let models_view = cx.new(|cx| ModelsView::new(window, cx));

    let cluster_view = cx.new(|cx| {
      let tabs = vec![
        GroupTab::new("Nodes", CurrentView::Nodes, ResourceScreen::<NodeInfo>::new),
        GroupTab::new("Events", CurrentView::Events, ResourceScreen::<EventInfo>::new),
        GroupTab::new(
          "Namespaces",
          CurrentView::Namespaces,
          ResourceScreen::<NamespaceInfo>::new,
        ),
      ];
      ClusterGroup::new(tabs, cx)
    });
    let clusters_view = cx.new(|cx| {
      let tabs = vec![GroupTab::new(
        "Clusters",
        CurrentView::Clusters,
        ResourceScreen::<KubeContextInfo>::new,
      )];
      ClusterGroup::new(tabs, cx)
    });
    let workloads = cx.new(|cx| {
      let tabs = vec![
        GroupTab::new("Pods", CurrentView::Pods, ResourceScreen::<PodInfo>::new),
        GroupTab::new(
          "Deployments",
          CurrentView::Deployments,
          ResourceScreen::<DeploymentInfo>::new,
        ),
        GroupTab::new(
          "Stateful sets",
          CurrentView::StatefulSets,
          ResourceScreen::<StatefulSetInfo>::new,
        ),
        GroupTab::new(
          "Daemon sets",
          CurrentView::DaemonSets,
          ResourceScreen::<DaemonSetInfo>::new,
        ),
        GroupTab::new("Jobs", CurrentView::Jobs, ResourceScreen::<JobInfo>::new),
        GroupTab::new("Cron jobs", CurrentView::CronJobs, ResourceScreen::<CronJobInfo>::new),
      ];
      ClusterGroup::new(tabs, cx)
    });
    let networking = cx.new(|cx| {
      let tabs = vec![
        GroupTab::new("Services", CurrentView::Services, ResourceScreen::<ServiceInfo>::new),
        GroupTab::new("Ingresses", CurrentView::Ingresses, ResourceScreen::<IngressInfo>::new),
      ];
      ClusterGroup::new(tabs, cx)
    });
    let config = cx.new(|cx| {
      let tabs = vec![
        GroupTab::new(
          "Config maps",
          CurrentView::ConfigMaps,
          ResourceScreen::<ConfigMapInfo>::new,
        ),
        GroupTab::new("Secrets", CurrentView::Secrets, ResourceScreen::<SecretInfo>::new),
      ];
      ClusterGroup::new(tabs, cx)
    });
    let storage = cx.new(|cx| {
      let tabs = vec![GroupTab::new(
        "Volume claims",
        CurrentView::Pvcs,
        ResourceScreen::<PvcInfo>::new,
      )];
      ClusterGroup::new(tabs, cx)
    });
    let dashboard_view = cx.new(|cx| DashboardView::new(window, cx));

    // Focus the app immediately so keyboard shortcuts work
    focus_handle.focus(window, cx);

    Self {
      docker_state,
      machines_view,
      prune_view,
      containers_view,
      compose_view,
      volumes_view,
      images_view,
      networks_view,
      activity_view,
      settings_view,
      models_view,
      cluster_view,
      clusters_view,
      dashboard_view,
      workloads,
      networking,
      config,
      storage,
      pending_notifications: Vec::new(),
      focus_handle,
      show_shortcuts_overlay: false,
      command_palette: None,
      global_search: None,
      pending_palette_action: None,
      has_loaded: false,
    }
  }

  fn open_global_search(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    if self.global_search.is_some() {
      return; // Already open
    }

    let search = cx.new(|cx| GlobalSearch::new(window, cx));

    // Subscribe to search events - use subscribe_in to get window access for focus restoration
    cx.subscribe_in(
      &search,
      window,
      |this, _search, event: &GlobalSearchEvent, window, cx| {
        match event {
          GlobalSearchEvent::Close => {
            this.global_search = None;
            // Restore focus to the app so keyboard shortcuts work
            this.focus_handle.focus(window, cx);
          }
          GlobalSearchEvent::Navigate { view, selection } => {
            // Navigate to the view and set selection
            crate::services::set_view(*view, cx);
            this.docker_state.update(cx, |state, cx| {
              state.set_selection(selection.clone());
              cx.emit(StateChanged::SelectionChanged);
            });
          }
        }
        cx.notify();
      },
    )
    .detach();

    self.global_search = Some(search);
    cx.notify();
  }

  fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
    if self.command_palette.is_some() {
      return; // Already open
    }

    let palette = cx.new(|cx| CommandPalette::new(window, cx));

    // Subscribe to palette events - use subscribe_in to get window access for focus restoration
    cx.subscribe_in(
      &palette,
      window,
      |this, _palette, event: &CommandPaletteEvent, window, cx| {
        match event {
          CommandPaletteEvent::Close => {
            this.command_palette = None;
            // Restore focus to the app so keyboard shortcuts work
            this.focus_handle.focus(window, cx);
          }
          CommandPaletteEvent::Action(action) => {
            this.pending_palette_action = Some(*action);
          }
        }
        cx.notify();
      },
    )
    .detach();

    self.command_palette = Some(palette);
    cx.notify();
  }

  fn toggle_shortcuts_overlay(&mut self, cx: &mut Context<'_, Self>) {
    self.show_shortcuts_overlay = !self.show_shortcuts_overlay;
    cx.notify();
  }

  fn render_shortcuts_overlay(cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let shortcuts = crate::keybindings::get_all_shortcuts();
    let colors = cx.theme().colors;

    // Group shortcuts by category
    let mut categories: std::collections::HashMap<&str, Vec<_>> = std::collections::HashMap::new();
    for shortcut in &shortcuts {
      categories.entry(shortcut.category).or_default().push(shortcut);
    }

    // Helper to render a single shortcut row
    let render_shortcut = |description: &'static str,
                           keys: &'static str,
                           fg: gpui_kit::Hsla,
                           muted: gpui_kit::Hsla,
                           bg: gpui_kit::Hsla,
                           border: gpui_kit::Hsla| {
      h_flex()
        .py(px(6.))
        .gap(px(12.))
        .justify_between()
        .child(div().text_sm().text_color(muted).child(description))
        .child(h_flex().gap(px(4.)).children(keys.split('+').map(move |key| {
          div()
            .px(px(8.))
            .py(px(3.))
            .bg(bg)
            .border_1()
            .border_color(border)
            .rounded(px(6.))
            .text_xs()
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .text_color(fg)
            .child(key.trim())
        })))
    };

    // Helper to render a category section
    let render_category = |name: &'static str,
                           items: &[&crate::keybindings::KeyboardShortcut],
                           fg: gpui_kit::Hsla,
                           muted: gpui_kit::Hsla,
                           bg: gpui_kit::Hsla,
                           border: gpui_kit::Hsla| {
      v_flex()
        .gap(px(4.))
        .child(
          div()
            .text_sm()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(fg)
            .pb(px(8.))
            .mb(px(4.))
            .border_b_1()
            .border_color(border)
            .child(name),
        )
        .children(
          items
            .iter()
            .map(move |shortcut| render_shortcut(shortcut.description, shortcut.keys, fg, muted, bg, border)),
        )
    };

    let fg = colors.foreground;
    let muted = colors.muted_foreground;
    let bg = colors.sidebar;
    let border = colors.border;
    let background = colors.background;

    // Get categories
    let navigation = categories.get("Navigation").cloned().unwrap_or_default();
    let general = categories.get("General").cloned().unwrap_or_default();
    let containers = categories.get("Containers").cloned().unwrap_or_default();

    div()
      .id("shortcuts-overlay")
      .absolute()
      .inset_0()
      .bg(gpui_kit::hsla(0.0, 0.0, 0.0, 0.6))
      .flex()
      .items_center()
      .justify_center()
      .on_mouse_down(
        gpui_kit::MouseButton::Left,
        cx.listener(|this, _ev, _window, cx| {
          this.show_shortcuts_overlay = false;
          cx.notify();
        }),
      )
      .child(
        div()
          .on_mouse_down(gpui_kit::MouseButton::Left, |_ev, _window, cx| {
            cx.stop_propagation();
          })
          .bg(background)
          .border_1()
          .border_color(border)
          .rounded(px(12.))
          .shadow_lg()
          .w(px(750.))
          .max_h(px(550.))
          .overflow_hidden()
          .child(
            v_flex()
              .size_full()
              // Header
              .child(
                h_flex()
                  .px(px(24.))
                  .py(px(16.))
                  .border_b_1()
                  .border_color(border)
                  .justify_between()
                  .items_center()
                  .child(
                    h_flex()
                      .gap(px(12.))
                      .items_center()
                      .child(
                        div()
                          .p(px(8.))
                          .bg(bg)
                          .rounded(px(8.))
                          .child(Icon::new(IconName::Info).size(px(20.)).text_color(fg)),
                      )
                      .child(
                        div()
                          .text_lg()
                          .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                          .text_color(fg)
                          .child("Keyboard Shortcuts"),
                      ),
                  )
                  .child(
                    h_flex()
                      .gap(px(4.))
                      .items_center()
                      .child(
                        div()
                          .px(px(6.))
                          .py(px(2.))
                          .bg(bg)
                          .border_1()
                          .border_color(border)
                          .rounded(px(4.))
                          .text_xs()
                          .text_color(muted)
                          .child("Esc"),
                      )
                      .child(
                        div()
                          .text_xs()
                          .text_color(muted)
                          .child("to close"),
                      ),
                  ),
              )
              // Content - Two columns
              .child(
                h_flex()
                  .flex_1()
                  .overflow_y_scrollbar()
                  .p(px(24.))
                  .gap(px(32.))
                  // Left column - Navigation
                  .child(
                    v_flex()
                      .flex_1()
                      .gap(px(20.))
                      .child(render_category("Navigation", &navigation, fg, muted, bg, border))
                  )
                  // Right column - General & Containers
                  .child(
                    v_flex()
                      .flex_1()
                      .gap(px(20.))
                      .child(render_category("General", &general, fg, muted, bg, border))
                      .child(render_category("Containers", &containers, fg, muted, bg, border))
                  ),
              ),
          ),
      )
  }

  fn show_setup_dialog(window: &mut Window, cx: &mut Context<'_, Self>) {
    let dialog_entity = cx.new(SetupDialog::new);

    window.open_dialog(cx, move |dialog, _window, _cx| {
      let dialog_clone = dialog_entity.clone();

      dialog
        .title("Setup")
        .min_w(px(550.))
        .child(dialog_entity.clone())
        .footer(DialogFooter::new().children({
          let dialog_for_refresh = dialog_clone.clone();

          vec![
            Button::new("refresh")
              .label("Check again")
              .ghost()
              .on_click({
                let dialog = dialog_for_refresh.clone();
                move |_ev, _window, cx| {
                  dialog.update(cx, |d, cx| {
                    d.refresh_status(cx);
                    cx.notify();
                  });
                }
              })
              .into_any_element(),
            Button::new("continue")
              .label("Close")
              .primary()
              .on_click(move |_ev, window, cx| {
                window.close_dialog(cx);
              })
              .into_any_element(),
          ]
        }))
    });
  }

  fn render_sidebar(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let state = self.docker_state.read(cx);
    let current_view = state.current_view;

    // Get active machine name for the Docker section header
    let docker_header = if let Some(active) = &state.active_machine {
      format!("Docker ({})", active.name())
    } else {
      "Docker".to_string()
    };

    // Optional features driven by settings + platform.
    // Colima is required on macOS (where it's the container runtime); on Linux/
    // Windows it's an opt-in feature controlled by Settings.
    let settings = crate::state::settings_state(cx).read(cx).settings.clone();
    let show_kubernetes = settings.kubernetes_enabled;
    // The Machines view always lists at least the Host runtime; Colima
    // VMs show up as additional rows when Colima is enabled. Don't gate
    // the menu item behind `colima_enabled`.
    let _ = settings.colima_enabled;

    Sidebar::new("app-sidebar")
            .w(rems(SIDEBAR_WIDTH))
            .collapsible(false)
            // Sidebar discards padding set on it; the header slot is the
            // only way to keep the traffic lights clear of the first group.
            .header(div().h(px(28.)))
            .child(
                SidebarGroup::new("Overview").child(
                    SidebarMenu::new().child(
                        SidebarMenuItem::new("Dashboard")
                            .icon(IconName::LayoutDashboard)
                            .active(current_view == CurrentView::Dashboard)
                            .on_click(cx.listener(|_this, _ev, _window, cx| {
                                crate::services::set_view(CurrentView::Dashboard, cx);
                            })),
                    ),
                ),
            )
            .child(
                SidebarGroup::new(docker_header).child(
                    SidebarMenu::new()
                        .child(
                            SidebarMenuItem::new("Containers")
                                .icon(AppIcon::Container)
                                .active(current_view == CurrentView::Containers)
                                .on_click(cx.listener(|_this, _ev, _window, cx| {
                                    crate::services::set_view(CurrentView::Containers, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new("Compose")
                                .icon(AppIcon::Compose)
                                .active(current_view == CurrentView::Compose)
                                .on_click(cx.listener(|_this, _ev, _window, cx| {
                                    crate::services::set_view(CurrentView::Compose, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new("Volumes")
                                .icon(AppIcon::Volume)
                                .active(current_view == CurrentView::Volumes)
                                .on_click(cx.listener(|_this, _ev, _window, cx| {
                                    crate::services::set_view(CurrentView::Volumes, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new("Images")
                                .icon(AppIcon::Image)
                                .active(current_view == CurrentView::Images)
                                .on_click(cx.listener(|_this, _ev, _window, cx| {
                                    crate::services::set_view(CurrentView::Images, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new("Networks")
                                .icon(AppIcon::Network)
                                .active(current_view == CurrentView::Networks)
                                .on_click(cx.listener(|_this, _ev, _window, cx| {
                                    crate::services::set_view(CurrentView::Networks, cx);
                                })),
                        ),
                ),
            )
            .when(show_kubernetes, |sidebar| {
                // Workload + Config + Service tabs collapse the per-resource
                // sidebar entries (was 9, now 3) — the deep-link CurrentView
                // variants for individual resources still resolve via command
                // palette / global search.
                let workloads_active = matches!(
                    current_view,
                    CurrentView::Workloads
                        | CurrentView::Pods
                        | CurrentView::Deployments
                        | CurrentView::StatefulSets
                        | CurrentView::DaemonSets
                        | CurrentView::Jobs
                        | CurrentView::CronJobs
                );
                let networking_active = matches!(
                    current_view,
                    CurrentView::Networking | CurrentView::Services | CurrentView::Ingresses
                );
                let config_active = matches!(
                    current_view,
                    CurrentView::Config | CurrentView::ConfigMaps | CurrentView::Secrets
                );
                sidebar.child(
                    SidebarGroup::new("Kubernetes").child(
                        SidebarMenu::new()
                            .child(
                                SidebarMenuItem::new("Clusters")
                                    .icon(IconName::Globe)
                                    .active(current_view == CurrentView::Clusters)
                                    .on_click(cx.listener(|_this, _ev, _window, cx| {
                                        crate::services::set_view(CurrentView::Clusters, cx);
                                    })),
                            )
                            .child(
                                SidebarMenuItem::new("Overview")
                                    .icon(IconName::LayoutDashboard)
                                    .active(matches!(
                                        current_view,
                                        CurrentView::Cluster
                                            | CurrentView::Nodes
                                            | CurrentView::Events
                                            | CurrentView::Namespaces
                                    ))
                                    .on_click(cx.listener(|_this, _ev, _window, cx| {
                                        crate::services::set_view(CurrentView::Cluster, cx);
                                    })),
                            )
                            .child(
                                SidebarMenuItem::new("Workloads")
                                    .icon(AppIcon::Pod)
                                    .active(workloads_active)
                                    .on_click(cx.listener(|_this, _ev, _window, cx| {
                                        crate::services::set_view(CurrentView::Workloads, cx);
                                    })),
                            )
                            .child(
                                SidebarMenuItem::new("Networking")
                                    .icon(AppIcon::Service)
                                    .active(networking_active)
                                    .on_click(cx.listener(|_this, _ev, _window, cx| {
                                        crate::services::set_view(CurrentView::Networking, cx);
                                    })),
                            )
                            .child(
                                SidebarMenuItem::new("Config")
                                    .icon(IconName::Settings)
                                    .active(config_active)
                                    .on_click(cx.listener(|_this, _ev, _window, cx| {
                                        crate::services::set_view(CurrentView::Config, cx);
                                    })),
                            )
                            .child(
                                SidebarMenuItem::new("Storage")
                                    .icon(IconName::Folder)
                                    .active(matches!(
                                        current_view,
                                        CurrentView::Storage | CurrentView::Pvcs
                                    ))
                                    .on_click(cx.listener(|_this, _ev, _window, cx| {
                                        crate::services::set_view(CurrentView::Storage, cx);
                                    })),
                            ),
                    ),
                )
            })
            .child(
                SidebarGroup::new("Runtimes").child({
                    let menu = SidebarMenu::new().child(
                        SidebarMenuItem::new("Machines")
                            .icon(AppIcon::Machine)
                            .active(current_view == CurrentView::Machines)
                            .on_click(cx.listener(|_this, _ev, _window, cx| {
                                crate::services::set_view(CurrentView::Machines, cx);
                            })),
                    );
                    // AI Models view: krunkit + colima model. macOS Apple Silicon only.
                    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                    let menu = menu.child(
                        SidebarMenuItem::new("Models")
                            .icon(IconName::Bot)
                            .active(current_view == CurrentView::Models)
                            .on_click(cx.listener(|_this, _ev, _window, cx| {
                                crate::services::set_view(CurrentView::Models, cx);
                            })),
                    );
                    menu
                }),
            )
            .child(
                SidebarGroup::new("General").child(
                    SidebarMenu::new()
                        .child(
                            SidebarMenuItem::new("Activity Monitor")
                                .icon(AppIcon::Activity)
                                .active(current_view == CurrentView::ActivityMonitor)
                                .on_click(cx.listener(|_this, _ev, _window, cx| {
                                    crate::services::set_view(CurrentView::ActivityMonitor, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new("Prune")
                                .icon(AppIcon::Trash)
                                .active(current_view == CurrentView::Prune)
                                .on_click(cx.listener(|_this, _ev, _window, cx| {
                                    crate::services::set_view(CurrentView::Prune, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new("Settings")
                                .icon(AppIcon::Settings)
                                .active(current_view == CurrentView::Settings)
                                .on_click(cx.listener(|_this, _ev, _window, cx| {
                                    crate::services::set_view(CurrentView::Settings, cx);
                                })),
                        ),
                ),
            )
  }

  fn render_content(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
    let state = self.docker_state.read(cx);

    match state.current_view {
      CurrentView::Workloads
      | CurrentView::Pods
      | CurrentView::Deployments
      | CurrentView::StatefulSets
      | CurrentView::DaemonSets
      | CurrentView::Jobs
      | CurrentView::CronJobs => div().size_full().child(self.workloads.clone()),
      CurrentView::Networking | CurrentView::Services | CurrentView::Ingresses => {
        div().size_full().child(self.networking.clone())
      }
      CurrentView::Config | CurrentView::ConfigMaps | CurrentView::Secrets => {
        div().size_full().child(self.config.clone())
      }
      CurrentView::Storage | CurrentView::Pvcs => div().size_full().child(self.storage.clone()),
      CurrentView::Machines => div().size_full().child(self.machines_view.clone()),
      CurrentView::Prune => div().size_full().child(self.prune_view.clone()),
      CurrentView::Containers => div().size_full().child(self.containers_view.clone()),
      CurrentView::Compose => div().size_full().child(self.compose_view.clone()),
      CurrentView::Volumes => div().size_full().child(self.volumes_view.clone()),
      CurrentView::Images => div().size_full().child(self.images_view.clone()),
      CurrentView::Networks => div().size_full().child(self.networks_view.clone()),
      CurrentView::ActivityMonitor => div().size_full().child(self.activity_view.clone()),
      CurrentView::Settings => div().size_full().child(self.settings_view.clone()),
      CurrentView::Models => div().size_full().child(self.models_view.clone()),
      CurrentView::Cluster | CurrentView::Nodes | CurrentView::Events | CurrentView::Namespaces => {
        div().size_full().child(self.cluster_view.clone())
      }
      CurrentView::Clusters => div().size_full().child(self.clusters_view.clone()),
      CurrentView::Dashboard => div().size_full().child(self.dashboard_view.clone()),
    }
  }

  fn render_task_bar(cx: &App) -> Option<impl IntoElement + use<>> {
    let tasks = task_manager(cx);
    let running_tasks: Vec<_> = tasks.read(cx).running_tasks().into_iter().cloned().collect();

    if running_tasks.is_empty() {
      return None;
    }

    let colors = &cx.theme().colors;

    Some(
      h_flex()
        .w_full()
        .py(px(8.))
        .px(px(16.))
        .bg(colors.sidebar)
        .border_t_1()
        .border_color(colors.border)
        .gap(px(16.))
        .items_center()
        .children(running_tasks.iter().map(|task| {
          let progress = task.stage_progress();
          let status_text = task.display_status();
          let has_stages = !task.stages.is_empty();

          h_flex()
            .flex_1()
            .gap(px(10.))
            .items_center()
            // Activity indicator (spinning)
            .child(spinning_loader(px(16.), colors.primary))
            // Task name and stage
            .child(
              v_flex()
                .gap(px(2.))
                .child(
                  div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(colors.foreground)
                    .child(task.description.clone()),
                )
                .child(
                  div()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(status_text),
                ),
            )
            // Progress bar (if staged)
            .when(has_stages, |el| {
              el.child(
                div()
                  .flex_1()
                  .h(px(4.))
                  .rounded(px(2.))
                  .bg(colors.border)
                  .child(
                    div()
                      .h_full()
                      .rounded(px(2.))
                      .bg(colors.primary)
                      .w(gpui_kit::relative(progress)),
                  ),
              )
            })
            // Stage counter (if staged)
            .when(has_stages, |el| {
              el.child(
                div()
                  .text_xs()
                  .text_color(colors.muted_foreground)
                  .child(format!(
                    "{}/{}",
                    task.current_stage + 1,
                    task.stages.len()
                  )),
              )
            })
        })),
    )
  }

  fn execute_palette_action(&mut self, action: PaletteAction, window: &mut Window, cx: &mut Context<'_, Self>) {
    match action {
      // Navigation actions
      PaletteAction::Navigate(view) => {
        crate::services::set_view(view, cx);
      }

      // Refresh actions
      PaletteAction::RefreshAll => {
        crate::services::load_initial_data(cx);
      }
      PaletteAction::RefreshContainers => {
        crate::services::refresh_containers(cx);
      }
      PaletteAction::RefreshImages => {
        crate::services::refresh_images(cx);
      }
      PaletteAction::RefreshVolumes => {
        crate::services::refresh_volumes(cx);
      }
      PaletteAction::RefreshNetworks => {
        crate::services::refresh_networks(cx);
      }
      PaletteAction::RefreshMachines => {
        crate::services::refresh_machines(cx);
      }
      PaletteAction::RefreshPods => {
        crate::services::refresh_kind(K8sKind::Pod, cx);
      }
      PaletteAction::RefreshDeployments => {
        crate::services::refresh_kind(K8sKind::Deployment, cx);
      }
      PaletteAction::RefreshServices => {
        crate::services::refresh_kind(K8sKind::Service, cx);
      }

      // Dialog actions - use centralized dialog helpers
      PaletteAction::ShowPullImageDialog => {
        dialogs::open_pull_image_dialog(window, cx);
      }
      PaletteAction::ShowCreateVolumeDialog => {
        dialogs::open_create_volume_dialog(window, cx);
      }
      PaletteAction::ShowCreateNetworkDialog => {
        dialogs::open_create_network_dialog(window, cx);
      }
      PaletteAction::ShowCreateMachineDialog => {
        dialogs::open_create_machine_dialog(window, cx);
      }
      PaletteAction::ShowCreateDeploymentDialog => {
        dialogs::open_create_deployment_dialog(window, cx);
      }
      PaletteAction::ShowCreateServiceDialog => {
        dialogs::open_create_service_dialog(window, cx);
      }

      // Machine actions (default profile)
      PaletteAction::StartDefaultMachine => {
        crate::services::start_colima(None, cx);
      }
      PaletteAction::StopDefaultMachine => {
        crate::services::stop_colima(None, cx);
      }
      PaletteAction::RestartDefaultMachine => {
        crate::services::restart_colima(None, cx);
      }
      PaletteAction::UpdateDefaultMachineRuntime => {
        crate::services::update_machine_runtime("default".to_string(), cx);
      }
      PaletteAction::UpdateAllMachines => {
        crate::services::update_all_machines(cx);
      }
      PaletteAction::PruneMachineCache => {
        crate::services::prune_cache(false, cx);
      }

      // Kubernetes actions
      PaletteAction::ResetKubernetes => {
        Destructive::ResetKubernetes.request(window, cx);
      }
      PaletteAction::EnableKubernetes => {
        crate::services::enable_kubernetes("default".to_string(), cx);
      }

      // UI actions
      PaletteAction::ShowShortcuts => {
        self.show_shortcuts_overlay = true;
      }
      PaletteAction::ShowSetup => Self::show_setup_dialog(window, cx),
    }
    cx.notify();
  }
}

impl Render for DocksideApp {
  fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    // Push any pending notifications (centralized handling)
    for (notification_type, message) in self.pending_notifications.drain(..) {
      window.push_notification((notification_type, SharedString::from(message)), cx);
    }

    // Handle pending palette action (needs window access for dialogs)
    if let Some(action) = self.pending_palette_action.take() {
      self.execute_palette_action(action, window, cx);
    }

    let sidebar = self.render_sidebar(cx);
    let content = self.render_content(cx);
    let task_bar = Self::render_task_bar(cx);
    let show_shortcuts = self.show_shortcuts_overlay;
    let shortcuts_overlay = if show_shortcuts {
      Some(Self::render_shortcuts_overlay(cx))
    } else {
      None
    };
    let command_palette = self.command_palette.clone();
    let global_search = self.global_search.clone();

    // Get colors after mutable borrows are done
    let colors = &cx.theme().colors;
    let background = colors.background;

    // Focus the app on initial load only - don't steal focus from inputs/dialogs
    // The .track_focus() on the main element will handle focus for keyboard shortcuts
    // when the user clicks on the main app area (via the on_click handler below)

    h_flex()
      .id("dockside-app")
      .key_context("DocksideApp")
      .track_focus(&self.focus_handle)
      .size_full()
      .bg(background)
      .overflow_hidden()
      // Note: Removed on_click that was stealing focus from inputs.
      // The track_focus above handles keyboard shortcuts when the app is focused.
      // Focus is restored via subscribe handlers when command_palette/global_search close.
      // Navigation action handlers
      .on_action(cx.listener(|_this, _: &GoToContainers, _window, cx| {
        crate::services::set_view(CurrentView::Containers, cx);
      }))
      .on_action(cx.listener(|_this, _: &GoToCompose, _window, cx| {
        crate::services::set_view(CurrentView::Compose, cx);
      }))
      .on_action(cx.listener(|_this, _: &GoToImages, _window, cx| {
        crate::services::set_view(CurrentView::Images, cx);
      }))
      .on_action(cx.listener(|_this, _: &GoToVolumes, _window, cx| {
        crate::services::set_view(CurrentView::Volumes, cx);
      }))
      .on_action(cx.listener(|_this, _: &GoToNetworks, _window, cx| {
        crate::services::set_view(CurrentView::Networks, cx);
      }))
      .on_action(cx.listener(|_this, _: &GoToPods, _window, cx| {
        crate::services::set_view(CurrentView::Pods, cx);
      }))
      .on_action(cx.listener(|_this, _: &GoToDeployments, _window, cx| {
        crate::services::set_view(CurrentView::Deployments, cx);
      }))
      .on_action(cx.listener(|_this, _: &GoToServices, _window, cx| {
        crate::services::set_view(CurrentView::Services, cx);
      }))
      .on_action(cx.listener(|_this, _: &GoToMachines, _window, cx| {
        crate::services::set_view(CurrentView::Machines, cx);
      }))
      .on_action(cx.listener(|_this, _: &GoToActivityMonitor, _window, cx| {
        crate::services::set_view(CurrentView::ActivityMonitor, cx);
      }))
      .on_action(cx.listener(|_this, _: &GoToSettings, _window, cx| {
        crate::services::set_view(CurrentView::Settings, cx);
      }))
      // About dialog
      .on_action(cx.listener(|_this, _: &crate::menus::About, window, cx| {
        dialogs::open_about_dialog(window, cx);
      }))
      // Common action handlers
      .on_action(cx.listener(|_this, _: &Refresh, window, cx| {
        crate::services::load_initial_data(cx);
        window.push_notification(
          (NotificationType::Success, SharedString::from("Refreshed")),
          cx,
        );
      }))
      .on_action(cx.listener(|this, _: &ShowKeyboardShortcuts, _window, cx| {
        this.toggle_shortcuts_overlay(cx);
      }))
      // Command palette
      .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
        this.open_command_palette(window, cx);
      }))
      .on_action(cx.listener(|this, _: &NewResource, window, cx| {
        let current_view = this.docker_state.read(cx).current_view;
        match current_view {
          CurrentView::Containers => {
            dialogs::open_create_container_dialog(window, cx);
          }
          CurrentView::Images => {
            dialogs::open_pull_image_dialog(window, cx);
          }
          CurrentView::Volumes => {
            dialogs::open_create_volume_dialog(window, cx);
          }
          CurrentView::Networks => {
            dialogs::open_create_network_dialog(window, cx);
          }
          CurrentView::Machines => {
            dialogs::open_create_machine_dialog(window, cx);
          }
          CurrentView::Deployments => {
            dialogs::open_create_deployment_dialog(window, cx);
          }
          CurrentView::Services => {
            dialogs::open_create_service_dialog(window, cx);
          }
          _ => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("No create action for this view.")),
              cx,
            );
          }
        }
      }))
      .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
        this.open_global_search(window, cx);
      }))
      // Resource actions - use global selection
      .on_action(cx.listener(|this, _: &StartSelected, window, cx| {
        let selection = this.docker_state.read(cx).selection.clone();
        match selection {
          Selection::Container(container) => {
            crate::services::start_container(container.id, cx);
          }
          Selection::Machine(MachineId::Colima(name)) => {
            crate::services::start_machine(name, cx);
          }
          Selection::Machine(MachineId::Host) => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Host Docker is managed by the system.")),
              cx,
            );
          }
          Selection::None => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Select a resource first.")),
              cx,
            );
          }
          _ => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Start not available for this resource type.")),
              cx,
            );
          }
        }
      }))
      .on_action(cx.listener(|this, _: &StopSelected, window, cx| {
        let selection = this.docker_state.read(cx).selection.clone();
        match selection {
          Selection::Container(container) => {
            crate::services::stop_container(container.id, cx);
          }
          Selection::Machine(MachineId::Colima(name)) => {
            crate::services::stop_machine(name, cx);
          }
          Selection::Machine(MachineId::Host) => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Host Docker is managed by the system.")),
              cx,
            );
          }
          Selection::None => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Select a resource first.")),
              cx,
            );
          }
          _ => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Stop not available for this resource type.")),
              cx,
            );
          }
        }
      }))
      .on_action(cx.listener(|this, _: &RestartSelected, window, cx| {
        let selection = this.docker_state.read(cx).selection.clone();
        match selection {
          Selection::Container(container) => {
            crate::services::restart_container(container.id, cx);
          }
          Selection::Machine(MachineId::Colima(name)) => {
            crate::services::restart_machine(name, cx);
          }
          Selection::Machine(MachineId::Host) => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Host Docker is managed by the system.")),
              cx,
            );
          }
          Selection::Pod { name, namespace } => {
            crate::services::restart_pod(name, namespace, cx);
          }
          Selection::Deployment { name, namespace } => {
            crate::services::rollout_restart(&ObjectRef { kind: K8sKind::Deployment, name, namespace }, cx);
          }
          Selection::StatefulSet { name, namespace } => {
            crate::services::rollout_restart(&ObjectRef { kind: K8sKind::StatefulSet, name, namespace }, cx);
          }
          Selection::DaemonSet { name, namespace } => {
            crate::services::rollout_restart(&ObjectRef { kind: K8sKind::DaemonSet, name, namespace }, cx);
          }
          Selection::None => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Select a resource first.")),
              cx,
            );
          }
          _ => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Restart not available for this resource type.")),
              cx,
            );
          }
        }
      }))
      .on_action(cx.listener(|this, _: &DeleteSelected, window, cx| {
        let selection = this.docker_state.read(cx).selection.clone();
        if let Some(action) = Destructive::delete_selection(&selection) {
          action.request(window, cx);
          return;
        }
        let reason = match selection {
          Selection::Node(_) => "Nodes can't be deleted from here. Use cordon or drain instead.",
          Selection::Machine(_) => "The host machine can't be deleted.",
          _ => "Select a resource first.",
        };
        window.push_notification((NotificationType::Info, SharedString::from(reason)), cx);
      }))
      .on_action(cx.listener(|this, _: &ViewLogs, window, cx| {
        let selection = this.docker_state.read(cx).selection.clone();
        match selection {
          Selection::Container(container) => {
            crate::services::open_container_tab(&container.id, DetailTab::Logs, cx);
          }
          Selection::Pod { name, namespace } => {
            crate::services::set_view(CurrentView::Pods, cx);
            crate::services::open_object(&ObjectRef { kind: K8sKind::Pod, name, namespace }, DetailTab::Logs, cx);
          }
          _ => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Select a container or pod first.")),
              cx,
            );
          }
        }
      }))
      .on_action(cx.listener(|this, _: &OpenTerminal, window, cx| {
        let selection = this.docker_state.read(cx).selection.clone();
        match selection {
          Selection::Container(container) => {
            crate::services::open_container_tab(&container.id, DetailTab::Terminal, cx);
          }
          Selection::Pod { name, namespace } => {
            crate::services::set_view(CurrentView::Pods, cx);
            crate::services::open_object(&ObjectRef { kind: K8sKind::Pod, name, namespace }, DetailTab::Terminal, cx);
          }
          _ => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Select a container or pod first.")),
              cx,
            );
          }
        }
      }))
      .on_action(cx.listener(|this, _: &InspectSelected, window, cx| {
        let selection = this.docker_state.read(cx).selection.clone();
        match selection {
          Selection::Container(container) => {
            crate::services::open_container_tab(&container.id, DetailTab::Inspect, cx);
          }
          Selection::Image(image) => {
            crate::services::inspect_image(image.id, cx);
          }
          _ => {
            window.push_notification(
              (NotificationType::Info, SharedString::from("Select a container or image first.")),
              cx,
            );
          }
        }
      }))
      .child(
        div().h_full().flex_shrink_0().child(sidebar),
      )
      .child(
        div()
          .flex_1()
          .h_full()
          .overflow_hidden()
          .flex()
          .flex_col()
          .child(div().flex_1().overflow_hidden().child(content))
          .children(task_bar),
      )
      // Command palette
      .children(command_palette)
      // Global search
      .children(global_search)
      // Keyboard shortcuts overlay
      .children(shortcuts_overlay)
    // gpui-component layers
  }
}
