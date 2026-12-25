//! Initial data loading with platform-aware Docker runtime detection

use gpui_kit::App;

use crate::services::Tokio;
use crate::state::{StateChanged, docker_state, settings_state};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use dockside_core::colima::ColimaClient;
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
    // Get Colima VMs only on platforms that support it AND if enabled in settings
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let vms = if colima_enabled && platform.supports_colima() {
      ColimaClient::list().unwrap_or_default()
    } else {
      Vec::new()
    };

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let vms = Vec::new();

    // Determine the Docker runtime to use
    let runtime = if custom_socket.is_empty() {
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
    };

    (vms, runtime)
  });

  // Then spawn tokio task for Docker operations
  let tokio_task = Tokio::spawn(cx, async move {
    // Wait for colima info and runtime detection
    let (vms, runtime) = colima_task.await;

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

      let containers = docker.list_containers(true).await.unwrap_or_default();
      let images = docker.list_images(false).await.unwrap_or_default();
      let volumes = docker.list_volumes().await.unwrap_or_default();
      let networks = docker.list_networks().await.unwrap_or_default();

      // Build machines list: Host first (if present), then Colima VMs
      let mut machines: Vec<Machine> = Vec::new();
      if let Some(host) = host_machine {
        machines.push(host);
      }
      machines.extend(vms.into_iter().map(Machine::Colima));

      (machines, docker_info, None, containers, images, volumes, networks)
    } else {
      // No Docker connection - just return Colima VMs without host
      let machines: Vec<Machine> = vms.into_iter().map(Machine::Colima).collect();
      let error = connected.err().map(|e| e.to_string());
      (machines, None, error, vec![], vec![], vec![], vec![])
    }
  });

  cx.spawn(async move |cx| {
    let result = tokio_task.await;
    let (machines, docker_info, docker_error, containers, images, volumes, networks) = result.unwrap_or_default();
    if let Some(error) = &docker_error {
      tracing::warn!("Docker is not available: {error}");
    }

    cx.update(|cx| {
      state.update(cx, |state, cx| {
        // Set machines directly (includes Host + Colima VMs)
        state.set_machines(machines);
        state.docker_info = docker_info;
        state.docker_error = docker_error;
        state.set_containers(containers);
        state.set_images(images);
        state.set_volumes(volumes);
        state.set_networks(networks);
        state.is_loading = false;
        cx.emit(StateChanged::MachinesUpdated);
        cx.emit(StateChanged::ContainersUpdated);
        cx.emit(StateChanged::ImagesUpdated);
        cx.emit(StateChanged::VolumesUpdated);
        cx.emit(StateChanged::NetworksUpdated);
        cx.emit(StateChanged::Loading);
      });
    });
  })
  .detach();
}
