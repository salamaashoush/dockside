//! Network operations

use crate::services::finish_operation;
use gpui_kit::App;

use crate::services::{start_task, with_docker};
use crate::state::StateChanged;

pub fn refresh_networks(cx: &mut App) {
  super::refresh_list(
    cx,
    |docker| async move { docker.list_networks().await },
    |state| (&mut state.networks, &mut state.networks_state),
    StateChanged::NetworksUpdated,
  );
}

pub fn create_network(name: String, enable_ipv6: bool, subnet: Option<String>, cx: &mut App) {
  let task_id = start_task(cx, format!("Creating network {name}..."));
  let failure = format!("Failed to create network {name}");

  let tokio_task = with_docker(cx, move |docker| async move {
    docker.create_network(&name, enable_ipv6, subnet.as_deref()).await
  });

  finish_operation(cx, task_id, tokio_task, "Network created", failure, |_, cx| {
    refresh_networks(cx);
  });
}

pub fn connect_container_to_network(network_id: String, container_id: String, cx: &mut App) {
  let task_id = start_task(cx, format!("Connecting container to network {network_id}..."));
  let failure = format!("Failed to connect container to network {network_id}");

  let tokio_task = with_docker(cx, move |docker| async move {
    docker.connect_container_to_network(&network_id, &container_id).await
  });

  finish_operation(cx, task_id, tokio_task, "Container connected", failure, |(), cx| {
    refresh_networks(cx);
  });
}

pub fn disconnect_container_from_network(network_id: String, container_id: String, force: bool, cx: &mut App) {
  let task_id = start_task(cx, format!("Disconnecting container from network {network_id}..."));
  let failure = format!("Failed to disconnect container from network {network_id}");

  let tokio_task = with_docker(cx, move |docker| async move {
    docker
      .disconnect_container_from_network(&network_id, &container_id, force)
      .await
  });

  finish_operation(cx, task_id, tokio_task, "Container disconnected", failure, |(), cx| {
    refresh_networks(cx);
  });
}

pub fn delete_network(id: String, cx: &mut App) {
  let task_id = start_task(cx, "Deleting network...".to_string());

  let tokio_task = with_docker(cx, move |docker| async move { docker.remove_network(&id).await });

  finish_operation(
    cx,
    task_id,
    tokio_task,
    "Network deleted",
    "Failed to delete network",
    |(), cx| refresh_networks(cx),
  );
}
