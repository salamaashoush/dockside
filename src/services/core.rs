//! Core dispatcher types and Docker client management

use anyhow::Context as _;
use gpui_kit::{App, AppContext, Entity, EventEmitter, Global, Task};
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio::task::JoinError;

use crate::services::Tokio;
use crate::state::{StateChanged, docker_state};
use dockside_core::colima::{Machine, MachineId};
use dockside_core::docker::DockerClient;
use dockside_core::platform::DockerRuntime;

/// Shared Docker client - initialized once in `load_initial_data`
static DOCKER_CLIENT: std::sync::OnceLock<Arc<RwLock<Option<DockerClient>>>> = std::sync::OnceLock::new();

/// Get the shared Docker client handle
pub fn docker_client() -> Arc<RwLock<Option<DockerClient>>> {
  DOCKER_CLIENT.get_or_init(|| Arc::new(RwLock::new(None))).clone()
}

/// Run `work` against the connected Docker engine. The connection is fixed
/// here, so switching engine neither redirects the work nor waits for it.
pub fn with_docker<F, Fut, R>(cx: &mut App, work: F) -> Task<Result<anyhow::Result<R>, JoinError>>
where
  F: FnOnce(DockerClient) -> Fut + Send + 'static,
  Fut: Future<Output = anyhow::Result<R>> + Send,
  R: Send + 'static,
{
  let client = docker_client();
  let demo = super::is_demo();
  Tokio::spawn(cx, async move {
    if demo {
      std::future::pending::<()>().await;
    }
    let docker = client.read().await.clone();
    work(docker.context("Docker isn't connected")?).await
  })
}

/// The connected engine's address, for tools that make their own connection.
pub fn docker_host() -> Option<String> {
  let client = docker_client();
  client
    .try_read()
    .ok()
    .and_then(|docker| docker.as_ref().map(DockerClient::docker_host))
}

/// The machine whose engine is in use. One reached through an address from
/// Settings is recognized by it.
pub fn active_machine(cx: &App) -> Option<MachineId> {
  let state = docker_state(cx).read(cx);
  state.active_machine.clone().or_else(|| {
    let host = docker_host()?;
    let is_it = |machine: &&Machine| {
      machine
        .docker_socket()
        .is_some_and(|socket| address(&socket) == address(&host))
    };
    state.machines.iter().find(is_it).map(Machine::id)
  })
}

fn address(socket: &str) -> &str {
  socket.strip_prefix("unix://").unwrap_or(socket)
}

/// Like [`with_docker`], for reads whose caller shows the failure itself.
pub fn ask_docker<F, Fut, R>(cx: &mut App, work: F) -> Task<anyhow::Result<R>>
where
  F: FnOnce(DockerClient) -> Fut + Send + 'static,
  Fut: Future<Output = anyhow::Result<R>> + Send,
  R: Send + 'static,
{
  let answer = with_docker(cx, work);
  cx.spawn(async move |_| answer.await?)
}

/// Event emitted when a task completes (for UI to show notifications)
#[derive(Clone, Debug)]
pub enum DispatcherEvent {
  TaskCompleted { message: String },
  TaskFailed { error: String },
}

/// Central action dispatcher - handles all async operations
pub struct ActionDispatcher;

impl ActionDispatcher {
  pub fn new() -> Self {
    Self
  }
}

impl Default for ActionDispatcher {
  fn default() -> Self {
    Self::new()
  }
}

impl EventEmitter<DispatcherEvent> for ActionDispatcher {}

/// Global wrapper
pub struct GlobalActionDispatcher(pub Entity<ActionDispatcher>);

impl Global for GlobalActionDispatcher {}

/// Initialize the global action dispatcher
pub fn init_dispatcher(cx: &mut App) -> Entity<ActionDispatcher> {
  let dispatcher = cx.new(|_cx| ActionDispatcher::new());
  cx.set_global(GlobalActionDispatcher(dispatcher.clone()));
  dispatcher
}

/// Get the global dispatcher
pub fn dispatcher(cx: &App) -> Entity<ActionDispatcher> {
  cx.global::<GlobalActionDispatcher>().0.clone()
}

/// Switch the Docker runtime to a different machine
///
/// This disconnects the current Docker client and connects to a new runtime.
/// Used when switching between Host Docker and Colima VMs.
pub fn switch_runtime(machine_id: &MachineId, cx: &mut App) {
  let state = docker_state(cx);
  let disp = dispatcher(cx);
  let client_handle = docker_client();

  // Determine the runtime to use based on machine_id
  let runtime = match machine_id {
    MachineId::Host => DockerRuntime::native_default(),
    MachineId::Colima(profile) => DockerRuntime::Colima {
      profile: profile.clone(),
    },
  };

  let machine_id_clone = machine_id.clone();

  // bollard drives its socket on tokio, so connecting has to happen on
  // the tokio runtime rather than on a gpui executor.
  let connect = Tokio::spawn(cx, async move {
    let mut new_client = DockerClient::new(runtime);
    if new_client.connect().await.is_err() {
      return None;
    }
    let info = new_client.get_system_info().await.ok();
    let mut guard = client_handle.write().await;
    *guard = Some(new_client);
    Some(info)
  });

  cx.spawn(async move |cx| {
    let connected = connect.await.ok().flatten();

    if let Some(docker_info) = connected {
      // Update state with the new active machine
      cx.update(|cx| {
        state.update(cx, |state, cx| {
          state.docker_info = docker_info;
          state.docker_error = None;
          state.set_active(machine_id_clone.clone());
          cx.emit(StateChanged::RuntimeSwitched {
            machine_id: machine_id_clone,
          });
        });
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskCompleted {
            message: "Runtime switched successfully".to_string(),
          });
        });
        super::watchers::watch_docker(cx);
        super::refresh_models(cx);
      });
    } else {
      cx.update(|cx| {
        disp.update(cx, |_, cx| {
          cx.emit(DispatcherEvent::TaskFailed {
            error: "Failed to connect to Docker runtime".to_string(),
          });
        });
      });
    }
  })
  .detach();
}
