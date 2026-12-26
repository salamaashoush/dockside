//! Initial data loading with platform-aware Docker runtime detection

use gpui_kit::App;

use crate::services::Tokio;
use crate::state::{StateChanged, docker_state, settings_state};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use dockside_core::colima::Machine;
use dockside_core::docker::DockerClient;
use dockside_core::platform::{DockerRuntime, Platform, get_default_docker_socket};

use super::core::docker_client;

pub fn load_initial_data(cx: &mut App) {
  let state = docker_state(cx);
  let client_handle = docker_client();
  let platform = Platform::detect();

  // Get saved settings for Docker socket and Colima profile
  let settings = settings_state(cx).read(cx).settings.clone();
  let custom_socket = settings.docker_socket.clone();
  let colima_profile = settings.default_colima_profile.clone();
  let colima_enabled = settings.colima_enabled;

  // First, get colima VMs (if supported and enabled) and determine the Docker runtime
  let colima_task = cx.background_executor().spawn(async move {
    // Determine the Docker runtime to use

    if custom_socket.is_empty() {
      // Auto-detect runtime based on platform
      match platform {
        Platform::MacOS => {
          // Prefer Colima with configured profile on macOS
          DockerRuntime::Colima {
            profile: colima_profile,
          }
        }
        Platform::Linux | Platform::WindowsWsl2 => {
          // Try native Docker first (handles rootless socket too), then Colima.
          if let Some(socket_path) = get_default_docker_socket() {
            DockerRuntime::NativeDocker { socket_path }
          } else if colima_enabled {
            DockerRuntime::Colima {
              profile: colima_profile,
            }
          } else {
            // No socket detected and Colima disabled — return the default
            // path anyway so the connection error guides the user.
            DockerRuntime::native_default()
          }
        }
        Platform::Windows => {
          // On Windows, prefer an auto-detected WSL2 distro running Docker.
          DockerRuntime::detect_available()
            .into_iter()
            .next()
            .unwrap_or_else(|| DockerRuntime::wsl2_default("Ubuntu".to_string()))
        }
      }
    } else {
      // User specified a custom socket/connection string
      DockerRuntime::custom(&custom_socket)
    }
  });

  // Then spawn tokio task for Docker operations
  let tokio_task = Tokio::spawn(cx, async move {
    // Wait for colima info and runtime detection
    let runtime = colima_task.await;

    tracing::info!("Selected Docker runtime: {}", runtime.display_name());

    // Initialize the shared Docker client with the detected runtime
    let mut new_client = DockerClient::new(runtime);
    let connected = new_client.connect().await;

    // Store in the global if connected
    if connected.is_ok() {
      let mut guard = client_handle.write().await;
      *guard = Some(new_client);
      drop(guard);

      // Now use the shared client for all queries
      let guard = client_handle.read().await;
      let docker = guard.as_ref().unwrap();

      // Get host info for the current Docker daemon on every platform
      // where the daemon is reachable directly (Linux native, Windows
      // via WSL2 docker, custom remote sockets). On macOS the Docker
      // daemon lives inside a Colima VM so this is None and the VM
      // shows up under the Colima section instead.
      let docker_info = docker.get_system_info().await.ok();
      let host_machine: Option<Machine> = if cfg!(target_os = "macos") {
        None
      } else {
        docker_info.clone().map(Machine::Host)
      };

      (host_machine, docker_info, None)
    } else {
      let error = connected.err().map(|e| e.to_string());
      (None, None, error)
    }
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    let (host, docker_info, docker_error) = result.unwrap_or_default();
    if let Some(error) = &docker_error {
      tracing::warn!("Docker is not available: {error}");
    }

    cx.update(|cx| {
      let is_connected = docker_error.is_none();
      state.update(cx, |state, cx| {
        state.set_host(host);
        if let Some(error) = &docker_error {
          state.docker_unavailable(error);
          cx.emit(StateChanged::ContainersUpdated);
          cx.emit(StateChanged::ImagesUpdated);
          cx.emit(StateChanged::VolumesUpdated);
          cx.emit(StateChanged::NetworksUpdated);
        }
        state.docker_info = docker_info;
        state.docker_error = docker_error;
        state.is_loading = false;
        cx.emit(StateChanged::MachinesUpdated);
        cx.emit(StateChanged::Loading);
      });
      super::refresh_machines(cx);
      super::refresh_models(cx);
      if is_connected {
        super::refresh_containers(cx);
        super::refresh_images(cx);
        super::refresh_volumes(cx);
        super::refresh_networks(cx);
      }
    });
  })
  .detach();
}
