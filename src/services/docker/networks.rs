//! Network operations

use crate::services::finish_operation;
use dockside_core::docker::NetworkCreateConfig;
use gpui_kit::App;

use crate::services::{start_task, with_docker};
use crate::state::{StateChanged, docker_state};

pub fn refresh_networks(cx: &mut App) {
  super::refresh_list(
    cx,
    |docker| async move { docker.list_networks().await },
    |state| (&mut state.networks, &mut state.networks_state),
    StateChanged::NetworksUpdated,
  );
}

pub fn create_network(config: NetworkCreateConfig, cx: &mut App) {
  let name = config.name.clone();
  let task_id = start_task(cx, format!("Creating network {name}"));
  let (done, failure) = (
    format!("Created network {name}"),
    format!("Couldn't create network {name}"),
  );

  let tokio_task = with_docker(cx, move |docker| async move { docker.create_network(config).await });

  finish_operation(cx, task_id, tokio_task, done, failure, |(), cx| {
    refresh_networks(cx);
  });
}

fn names_of(network_id: &str, container_id: &str, cx: &App) -> (String, String) {
  let networks = &docker_state(cx).read(cx).networks;
  let network = networks.iter().find(|network| network.id == network_id);
  let network = network.map_or(network_id, |network| &network.name).to_string();
  (network, super::containers::name_of(container_id, cx))
}

pub fn connect_container_to_network(network_id: String, container_id: String, cx: &mut App) {
  let (network, container) = names_of(&network_id, &container_id, cx);
  let task_id = start_task(cx, format!("Connecting {container} to {network}"));
  let (done, failure) = (
    format!("Connected {container} to {network}"),
    format!("Couldn't connect {container} to {network}"),
  );

  let tokio_task = with_docker(cx, move |docker| async move {
    docker.connect_container_to_network(&network_id, &container_id).await
  });

  finish_operation(cx, task_id, tokio_task, done, failure, |(), cx| {
    refresh_networks(cx);
  });
}

pub fn disconnect_container_from_network(network_id: String, container_id: String, force: bool, cx: &mut App) {
  let (network, container) = names_of(&network_id, &container_id, cx);
  let task_id = start_task(cx, format!("Disconnecting {container} from {network}"));
  let (done, failure) = (
    format!("Disconnected {container} from {network}"),
    format!("Couldn't disconnect {container} from {network}"),
  );

  let tokio_task = with_docker(cx, move |docker| async move {
    docker
      .disconnect_container_from_network(&network_id, &container_id, force)
      .await
  });

  finish_operation(cx, task_id, tokio_task, done, failure, |(), cx| {
    refresh_networks(cx);
  });
}
