//! Docker resource operations

pub mod builds;
pub mod compose;
pub mod containers;
pub mod images;
pub mod networks;
pub mod volumes;

pub use builds::*;
pub use compose::*;
pub use containers::*;
pub use images::*;
pub use networks::*;
pub use volumes::*;

use gpui_kit::App;

use crate::services::with_docker;
use crate::state::{DockerState, LoadState, StateChanged, docker_state};
use dockside_core::docker::DockerClient;

/// List one kind of resource again. When that fails, what was listed before
/// stays and the failure is recorded beside it.
fn refresh_list<T, F, Fut>(
  cx: &mut App,
  list: F,
  slot: fn(&mut DockerState) -> (&mut Vec<T>, &mut LoadState),
  event: StateChanged,
) where
  T: Send + 'static,
  F: FnOnce(DockerClient) -> Fut + Send + 'static,
  Fut: Future<Output = anyhow::Result<Vec<T>>> + Send,
{
  let state = docker_state(cx);
  let listing = with_docker(cx, list);
  cx.spawn(async move |cx| {
    let result = listing.await.map_err(anyhow::Error::from).flatten();
    cx.update(|cx| {
      state.update(cx, |state, cx| {
        let (items, load) = slot(state);
        match result {
          Ok(listed) => {
            *items = listed;
            *load = LoadState::Loaded;
          }
          Err(err) => *load = LoadState::Error(format!("{err:#}")),
        }
        cx.emit(event);
      });
    });
  })
  .detach();
}
