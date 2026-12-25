use anyhow::{Context, Result};
use bollard::models::{EventMessage, EventMessageTypeEnum};
use bollard::query_parameters::EventsOptions;
use futures::StreamExt;

use super::DockerClient;

/// A kind of Docker resource that changed and should be listed again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DockerChange {
  Containers,
  Images,
  Volumes,
  Networks,
}

impl DockerChange {
  pub const ALL: [Self; 4] = [Self::Containers, Self::Images, Self::Volumes, Self::Networks];

  fn from_event(event: &EventMessage) -> Option<Self> {
    match event.typ? {
      // Each `docker exec` and health check emits several `exec_*` events
      // that change nothing we list.
      EventMessageTypeEnum::CONTAINER if event.action.as_deref()?.starts_with("exec_") => None,
      EventMessageTypeEnum::CONTAINER => Some(Self::Containers),
      EventMessageTypeEnum::IMAGE => Some(Self::Images),
      EventMessageTypeEnum::VOLUME => Some(Self::Volumes),
      EventMessageTypeEnum::NETWORK => Some(Self::Networks),
      _ => None,
    }
  }
}

impl DockerClient {
  /// Report changes until the engine closes the event stream.
  pub async fn watch(&self, mut on_change: impl FnMut(DockerChange)) -> Result<()> {
    let docker = self.client()?.clone();
    docker.ping().await.context("reaching the Docker engine")?;
    let mut events = docker.events(None::<EventsOptions>);
    while let Some(event) = events.next().await {
      if let Some(change) = DockerChange::from_event(&event.context("reading Docker events")?) {
        on_change(change);
      }
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn event(typ: EventMessageTypeEnum, action: &str) -> EventMessage {
    EventMessage {
      typ: Some(typ),
      action: Some(action.into()),
      ..EventMessage::default()
    }
  }

  #[test]
  fn volume_events_need_no_attributes() {
    let created = event(EventMessageTypeEnum::VOLUME, "create");
    assert_eq!(DockerChange::from_event(&created), Some(DockerChange::Volumes));
  }

  #[test]
  fn exec_noise_is_ignored() {
    let exec = event(EventMessageTypeEnum::CONTAINER, "exec_create: /bin/health");
    assert_eq!(DockerChange::from_event(&exec), None);
    let start = event(EventMessageTypeEnum::CONTAINER, "start");
    assert_eq!(DockerChange::from_event(&start), Some(DockerChange::Containers));
  }
}
