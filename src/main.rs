mod app;
mod assets;
mod colima;
mod docker;
mod keybindings;
mod kubernetes;
mod menus;
mod platform;
mod services;
mod state;
mod terminal;
// Tray icon is implemented for macOS only. gpui 0.2 has no Linux
// `Window::hide()` and shuts the run loop down on the last window
// close, so a tray-resident app is not viable without a fork.
#[cfg(not(target_os = "linux"))]
mod tray;
mod ui;
mod utils;

use std::path::PathBuf;
use std::rc::Rc;
#[cfg(not(target_os = "linux"))]
use std::time::Duration;

use gpui::{
  App, AppContext, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, px, size,
};
use gpui_component::{
  Root,
  theme::{Theme, ThemeConfig, ThemeRegistry, ThemeSet},
};
#[cfg(not(target_os = "linux"))]
use smol::Timer;
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

use platform::Platform;
use state::AppSettings;
#[cfg(not(target_os = "linux"))]
use state::CurrentView;
#[cfg(not(target_os = "linux"))]
use tray::{AppTray, menu_ids};

pub use assets::Assets;

/// Get platform-specific titlebar options
fn get_titlebar_options() -> TitlebarOptions {
  let platform = Platform::detect();

  match platform {
    Platform::MacOS => TitlebarOptions {
      title: Some("Dockside".into()),
      appears_transparent: true,
      traffic_light_position: Some(gpui::point(px(9.), px(9.))),
    },
    // Linux and Windows don't have traffic lights
    Platform::Linux | Platform::WindowsWsl2 | Platform::Windows => TitlebarOptions {
      title: Some("Dockside".into()),
      appears_transparent: false,
      traffic_light_position: None,
    },
  }
}

/// Open the main application window
fn open_main_window(cx: &mut App) -> WindowHandle<Root> {
  let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);

  let handle = cx
    .open_window(
      WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(get_titlebar_options()),
        ..Default::default()
      },
      |window, cx| {
        let view = cx.new(|cx| app::DocksideApp::new(window, cx));
        cx.new(|cx| Root::new(view, window, cx))
      },
    )
    .expect("Failed to open window");

  // Activate the window to ensure it receives keyboard focus
  cx.activate(true);

  handle
}

/// Get the themes directory path. Probes (in priority order):
///
/// 1. `$DOCKSIDE_THEMES_DIR` — explicit override.
/// 2. `<exe-parent>/../Resources/themes` — macOS `.app` bundle.
/// 3. `<exe-parent>/../lib/dockside/themes` — Linux `.deb` / `.pacman` /
///    `AppImage` layout where cargo-packager places `resources`.
/// 4. `<exe-parent>/themes` — portable tarball / dev `target/release` /
///    sibling-of-binary case.
/// 5. `/usr/lib/dockside/themes` — absolute fallback when the package
///    binary somehow lacks a usable parent (e.g. symlinked into
///    `~/.local/bin`).
/// 6. `/usr/share/dockside/themes` — alternate FHS share path.
/// 7. `./themes` — dev `cargo run` from the repo root.
fn get_themes_dir() -> Option<PathBuf> {
  if let Ok(env_dir) = std::env::var("DOCKSIDE_THEMES_DIR") {
    let path = PathBuf::from(env_dir);
    if path.exists() {
      return Some(path);
    }
  }

  if let Ok(exe_path) = std::env::current_exe()
    && let Some(parent) = exe_path.parent()
  {
    // macOS .app bundle: Contents/MacOS/dockside -> Contents/Resources/themes.
    if let Some(grand) = parent.parent() {
      let resources = grand.join("Resources").join("themes");
      if resources.exists() {
        return Some(resources);
      }
      // Linux package layout: /usr/bin/dockside -> /usr/lib/dockside/themes.
      let lib = grand.join("lib").join("dockside").join("themes");
      if lib.exists() {
        return Some(lib);
      }
    }
    // Sibling: /tarball/dockside -> /tarball/themes.
    let sibling = parent.join("themes");
    if sibling.exists() {
      return Some(sibling);
    }
  }

  for absolute in ["/usr/lib/dockside/themes", "/usr/share/dockside/themes"] {
    let path = PathBuf::from(absolute);
    if path.exists() {
      return Some(path);
    }
  }

  let dev_themes = PathBuf::from("./themes");
  if dev_themes.exists() {
    return Some(dev_themes);
  }

  None
}

/// Load a specific theme from JSON files synchronously
fn load_theme_sync(themes_dir: &PathBuf, theme_name: &str) -> Option<Rc<ThemeConfig>> {
  if !themes_dir.exists() {
    return None;
  }

  // Read all JSON files in themes directory
  let entries = std::fs::read_dir(themes_dir).ok()?;

  for entry in entries.flatten() {
    let path = entry.path();
    if !path.is_file() || path.extension().and_then(|s| s.to_str()) != Some("json") {
      continue;
    }
    let Ok(content) = std::fs::read_to_string(&path) else {
      continue;
    };
    let Ok(theme_set) = serde_json::from_str::<ThemeSet>(&content) else {
      continue;
    };
    for theme in theme_set.themes {
      if theme.name == theme_name {
        return Some(Rc::new(theme));
      }
    }
  }

  None
}

fn main() {
  // Default: info-level for our own crate, drop noisy third-party trace
  // streams (calloop event loop, blade GPU resource churn, Wayland/X11
  // client chatter, naga shader passes). Respect RUST_LOG when set so
  // developers can still crank verbosity for a specific crate.
  let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
    EnvFilter::new(
      "info,\
       calloop=warn,\
       calloop_wayland_source=warn,\
       wayland_client=warn,\
       wayland_backend=warn,\
       blade_graphics=warn,\
       blade_graphics::hal=warn,\
       naga=warn,\
       sctk=warn,\
       smithay_client_toolkit=warn",
    )
  });

  tracing_subscriber::registry()
    .with(filter)
    .with(tracing_subscriber::fmt::layer())
    .init();

  // Install the default rustls crypto provider (ring) for the whole process
  // before any TLS code runs (kube client, hyper-rustls, our own reverse
  // proxy). rustls 0.23 stopped picking a provider automatically when
  // multiple are linked; failing to install one panics on first use.
  rustls::crypto::ring::default_provider()
    .install_default()
    .expect("install default rustls CryptoProvider");

  let app = gpui_platform::application().with_assets(Assets);

  // Handle dock icon click when no windows are open (macOS-specific)
  #[cfg(target_os = "macos")]
  app.on_reopen(|cx| {
    if cx.windows().is_empty() {
      open_main_window(cx);
    } else {
      cx.activate(true);
    }
  });

  app.run(|cx: &mut App| {
    // Initialize gpui-component
    gpui_component::init(cx);

    // Load saved settings to get the user's preferred theme
    let settings = AppSettings::load();
    let saved_theme_name = settings.theme.theme_name().to_string();

    // Load and apply theme SYNCHRONOUSLY before window opens (prevents flicker)
    if let Some(themes_dir) = get_themes_dir() {
      // Load saved theme immediately
      if let Some(theme_config) = load_theme_sync(&themes_dir, &saved_theme_name) {
        Theme::global_mut(cx).apply_config(&theme_config);
      }

      // Also set up file watcher for hot reload — the callback re-reads
      // the *current* settings every time so it tracks theme changes
      // made through the Settings view.
      if let Err(err) = ThemeRegistry::watch_dir(themes_dir, cx, |cx| {
        let current = AppSettings::load().theme.theme_name().to_string();
        let key = SharedString::from(current);
        if let Some(theme) = ThemeRegistry::global(cx).themes().get(&key).cloned() {
          Theme::global_mut(cx).apply_config(&theme);
          cx.refresh_windows();
        }
      }) {
        tracing::warn!("Failed to watch themes directory: {}", err);
      }
    } else {
      tracing::warn!("Themes directory not found");
    }

    // Initialize global services
    services::init_services(cx);

    // Register keyboard shortcuts
    keybindings::register_keybindings(cx);

    // Set up native menu bar
    cx.set_menus(menus::app_menus());

    // Register menu action handlers
    register_menu_actions(cx);

    // Register command palette keybindings
    ui::command_palette::init(cx);

    // Register global search keybindings
    ui::global_search::init(cx);

    // Load initial data
    services::load_initial_data(cx);
    services::restore_last_view(cx);

    // Restore the persisted kubeconfig context + populate the switcher.
    services::bootstrap_kube_contexts(cx);

    // Start real-time resource watchers for automatic UI updates
    services::start_watchers(cx);

    // Open the main window
    open_main_window(cx);

    // Tray icon is disabled on Linux for now: gpui 0.2 stops the
    // calloop event loop the moment `state.windows.is_empty()`
    // (`gpui-0.2.2/src/platform/linux/wayland/client.rs:387-389`),
    // and there is no `Window::hide()` on Linux, so a tray-resident
    // app is impossible without forking gpui. Revisit once gpui
    // exposes hide/show or a "keep-alive" run-loop knob.
    #[cfg(not(target_os = "linux"))]
    cx.spawn(async move |cx| {
      Timer::after(Duration::from_millis(500)).await;
      cx.update(|_cx| {
        let tray = Box::new(AppTray::new());
        Box::leak(tray);
      });

      // Pump muda menu events back into the gpui main thread.
      let menu_receiver = muda::MenuEvent::receiver();
      loop {
        if let Ok(event) = menu_receiver.try_recv() {
          let id = event.id.0.as_str();
          cx.update(|cx| {
            handle_tray_menu_event(id, cx);
          });
        }
        Timer::after(Duration::from_millis(100)).await;
      }
    })
    .detach();
  });
}

/// Ensure window exists and activate it
#[cfg(not(target_os = "linux"))]
fn ensure_window_and_activate(cx: &mut App) {
  if cx.windows().is_empty() {
    open_main_window(cx);
  }
  cx.activate(true);
}

/// Handle tray menu events
#[cfg(not(target_os = "linux"))]
fn handle_tray_menu_event(id: &str, cx: &mut App) {
  match id {
    menu_ids::SHOW_APP => {
      ensure_window_and_activate(cx);
    }
    menu_ids::CONTAINERS => {
      ensure_window_and_activate(cx);
      services::set_view(CurrentView::Containers, cx);
    }
    menu_ids::COMPOSE => {
      ensure_window_and_activate(cx);
      services::set_view(CurrentView::Compose, cx);
    }
    menu_ids::VOLUMES => {
      ensure_window_and_activate(cx);
      services::set_view(CurrentView::Volumes, cx);
    }
    menu_ids::IMAGES => {
      ensure_window_and_activate(cx);
      services::set_view(CurrentView::Images, cx);
    }
    menu_ids::NETWORKS => {
      ensure_window_and_activate(cx);
      services::set_view(CurrentView::Networks, cx);
    }
    menu_ids::ACTIVITY => {
      ensure_window_and_activate(cx);
      services::set_view(CurrentView::ActivityMonitor, cx);
    }
    menu_ids::MACHINES => {
      ensure_window_and_activate(cx);
      services::set_view(CurrentView::Machines, cx);
    }
    menu_ids::START_COLIMA => {
      services::start_colima(None, cx);
    }
    menu_ids::STOP_COLIMA => {
      services::stop_colima(None, cx);
    }
    menu_ids::RESTART_COLIMA => {
      services::restart_colima(None, cx);
    }
    menu_ids::QUIT => {
      services::stop_watchers(cx);
      cx.quit();
    }
    _ => {}
  }
}

/// Register handlers for native menu actions
fn register_menu_actions(cx: &mut App) {
  cx.on_action(|_: &menus::Quit, cx| {
    services::stop_watchers(cx);
    cx.quit();
  });

  cx.on_action(|_: &menus::CloseWindow, cx| {
    if let Some(window) = cx.active_window() {
      window
        .update(cx, |_, window, _cx| {
          window.remove_window();
        })
        .ok();
    }
  });
}
