//! Docker's model runner, set up the way `docker model install-runner` does,
//! so that either finds what the other made.

use std::collections::HashMap;

use anyhow::{Context as _, Result};
use bollard::models::{
  ContainerCreateBody, DeviceMapping, HostConfig, PortBinding, RestartPolicy, RestartPolicyNameEnum,
};
use bollard::query_parameters::{
  CreateContainerOptions, InspectNetworkOptions, ListContainersOptions, RemoveContainerOptions, RemoveVolumeOptions,
  StartContainerOptions,
};

use super::{DockerClient, PullProgressEvent};

pub const MODEL_RUNNER_CONTAINER: &str = "docker-model-runner";
const IMAGE: &str = "docker/model-runner:latest";
const VOLUME: &str = "docker-model-runner-models";
const PORT: u16 = 12434;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRunnerContainer {
  pub id: String,
  pub is_running: bool,
  /// Where it listens on this computer, while it runs.
  pub port: Option<u16>,
}

/// What a machine needs to hand to a container for it to use the graphics
/// processor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Graphics {
  /// The group that may use the device.
  pub group: String,
}

impl Graphics {
  /// Prints the group if there is a device for it.
  pub const PROBE: &str = "test -d /dev/dri && getent group render | cut -d: -f3";

  pub fn from_probe(output: &str) -> Option<Self> {
    let group = output.trim();
    group.parse::<u32>().is_ok().then(|| Self {
      group: group.to_string(),
    })
  }
}

impl DockerClient {
  pub async fn find_model_runner(&self) -> Result<Option<ModelRunnerContainer>> {
    let label = "com.docker.model-runner.role=controller".to_string();
    let options = ListContainersOptions {
      all: true,
      filters: Some(HashMap::from([("label".to_string(), vec![label])])),
      ..Default::default()
    };
    let found = self.client()?.list_containers(Some(options)).await?.into_iter().next();
    Ok(found.map(|container| {
      let ports = container.ports.unwrap_or_default();
      let port = ports.iter().find(|port| port.private_port == PORT);
      ModelRunnerContainer {
        id: container.id.unwrap_or_default(),
        is_running: container.state.is_some_and(|state| state.to_string() == "running"),
        port: port.and_then(|port| port.public_port),
      }
    }))
  }

  /// Download the runner and start it. It answers without asking who calls,
  /// so only this computer and its containers can reach it.
  pub async fn create_model_runner(
    &self,
    graphics: Option<Graphics>,
    on_progress: impl FnMut(PullProgressEvent) + Send,
  ) -> Result<()> {
    self.pull_image_with_progress(IMAGE, None, on_progress).await?;
    let docker = self.client()?;
    let network = docker.inspect_network("bridge", None::<InspectNetworkOptions>).await?;
    let gateway = network
      .ipam
      .and_then(|ipam| ipam.config)
      .and_then(|configs| configs.into_iter().find_map(|config| config.gateway));
    // Another engine's runner may have the usual port.
    let port = if std::net::TcpListener::bind(("127.0.0.1", PORT)).is_ok() {
      Some(PORT.to_string())
    } else {
      None
    };
    let addresses = std::iter::once("127.0.0.1".to_string()).chain(gateway);
    let bindings = addresses.map(|address| PortBinding {
      host_ip: Some(address),
      host_port: port.clone(),
    });
    let exposed = format!("{PORT}/tcp");
    let config = ContainerCreateBody {
      image: Some(IMAGE.to_string()),
      env: Some(vec![
        format!("MODEL_RUNNER_PORT={PORT}"),
        "MODEL_RUNNER_ENVIRONMENT=moby".to_string(),
        "DO_NOT_TRACK=1".to_string(),
      ]),
      labels: Some(HashMap::from([
        ("com.docker.desktop.service".to_string(), "model-runner".to_string()),
        ("com.docker.model-runner.role".to_string(), "controller".to_string()),
      ])),
      exposed_ports: Some(vec![exposed.clone()]),
      host_config: Some(HostConfig {
        binds: Some(vec![format!("{VOLUME}:/models")]),
        port_bindings: Some(HashMap::from([(exposed, Some(bindings.collect()))])),
        restart_policy: Some(RestartPolicy {
          name: Some(RestartPolicyNameEnum::ALWAYS),
          ..Default::default()
        }),
        devices: graphics.as_ref().map(|_| {
          vec![DeviceMapping {
            path_on_host: Some("/dev/dri".to_string()),
            path_in_container: Some("/dev/dri".to_string()),
            cgroup_permissions: Some("rwm".to_string()),
          }]
        }),
        group_add: graphics.map(|graphics| vec![graphics.group]),
        ..Default::default()
      }),
      ..Default::default()
    };
    let options = CreateContainerOptions {
      name: Some(MODEL_RUNNER_CONTAINER.to_string()),
      ..Default::default()
    };
    docker.create_container(Some(options), config).await?;
    self.start_model_runner().await
  }

  pub async fn start_model_runner(&self) -> Result<()> {
    let docker = self.client()?;
    let started = docker.start_container(MODEL_RUNNER_CONTAINER, None::<StartContainerOptions>);
    started.await.map(drop).context("the model runner didn't start")
  }

  /// Remove the runner, and with it every model if `with_models`.
  pub async fn remove_model_runner(&self, with_models: bool) -> Result<()> {
    let docker = self.client()?;
    if let Some(runner) = self.find_model_runner().await? {
      let options = RemoveContainerOptions {
        force: true,
        ..Default::default()
      };
      docker.remove_container(&runner.id, Some(options)).await?;
    }
    if with_models {
      match docker.remove_volume(VOLUME, None::<RemoveVolumeOptions>).await {
        Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => {}
        removed => removed?,
      }
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn graphics_need_a_group() {
    assert_eq!(Graphics::from_probe("993\n"), Some(Graphics { group: "993".into() }));
    assert_eq!(Graphics::from_probe(""), None);
  }
}
