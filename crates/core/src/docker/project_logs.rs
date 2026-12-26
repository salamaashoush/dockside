//! What several containers write, as one log.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use tokio::sync::mpsc::{Sender, channel};
use tokio::task::JoinSet;

use super::{COMPOSE_PROJECT_LABEL, ContainerInfo, DockerClient};
use crate::logs::{LogChunk, MOST_WRITERS, too_many_writers};

const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// The service a container runs, and which of several it is.
fn source_of(container: &ContainerInfo, all: &[ContainerInfo]) -> Arc<str> {
  let label = |container: &ContainerInfo, name: &str| {
    let value = container.labels.get(&format!("com.docker.compose.{name}"));
    value.cloned().unwrap_or_default()
  };
  let service = label(container, "service");
  let is_scaled = all.iter().filter(|other| label(other, "service") == service).count() > 1;
  if is_scaled {
    format!("{service}-{}", label(container, "container-number")).into()
  } else {
    service.into()
  }
}

impl DockerClient {
  /// Follow the containers of a project, or of one service in it, including
  /// those that start later or again.
  pub async fn stream_project_logs(
    &self,
    project: &str,
    service: Option<&str>,
    tail: usize,
    chunks: Sender<LogChunk>,
  ) -> Result<()> {
    let is_wanted = |container: &ContainerInfo| {
      let is = |label: &str, value: &str| container.labels.get(label).is_some_and(|label| label == value);
      is(COMPOSE_PROJECT_LABEL, project) && service.is_none_or(|service| is("com.docker.compose.service", service))
    };
    self.stream_logs_of(is_wanted, source_of, tail, chunks).await
  }

  /// Follow every container that runs, now or later, except those of a
  /// cluster, which has names of its own for them.
  pub async fn stream_all_logs(&self, tail: usize, chunks: Sender<LogChunk>) -> Result<()> {
    let is_wanted = |container: &ContainerInfo| container.state.is_running() && !container.is_kubernetes();
    let name = |container: &ContainerInfo, _: &[ContainerInfo]| container.name.as_str().into();
    self.stream_logs_of(is_wanted, name, tail, chunks).await
  }

  async fn stream_logs_of(
    &self,
    is_wanted: impl Fn(&ContainerInfo) -> bool,
    name: impl Fn(&ContainerInfo, &[ContainerInfo]) -> Arc<str>,
    tail: usize,
    chunks: Sender<LogChunk>,
  ) -> Result<()> {
    // When what is known of a container ends. None while it is followed.
    let mut known: HashMap<String, Option<String>> = HashMap::new();
    let mut following = JoinSet::new();
    let mut has_told = false;
    loop {
      let mut containers = self.list_containers(true).await?;
      containers.retain(&is_wanted);
      for container in &containers {
        let since = match known.get(&container.id) {
          Some(Some(ended)) if container.state.is_running() => Some(ended.clone()),
          Some(_) => continue,
          None => None,
        };
        if following.len() >= MOST_WRITERS {
          if !std::mem::replace(&mut has_told, true) {
            chunks.send(too_many_writers()).await.ok();
          }
          break;
        }
        known.insert(container.id.clone(), None);
        let source = name(container, &containers);
        let (docker, id, chunks) = (self.clone(), container.id.clone(), chunks.clone());
        following.spawn(async move {
          let (sender, mut written) = channel::<LogChunk>(64);
          let mut last = since.clone().unwrap_or_default();
          let pass_on = async {
            while let Some(chunk) = written.recv().await {
              // Each begins with the time it was written, as wide as others.
              let at = chunk.bytes.split(|byte| *byte == b' ').next().unwrap_or_default();
              let at = String::from_utf8_lossy(at).into_owned();
              if since.as_ref().is_some_and(|since| at <= *since) {
                continue;
              }
              last = at;
              if chunks.send(chunk.from_source(&source)).await.is_err() {
                break;
              }
            }
          };
          let follow = docker.stream_container_logs(&id, tail, sender);
          let (result, ()) = tokio::join!(follow, pass_on);
          if let Err(err) = result {
            tracing::debug!("logs of {id}: {err:#}");
          }
          (id, last)
        });
      }
      tokio::select! {
        () = chunks.closed() => return Ok(()),
        () = tokio::time::sleep(LOOK_AGAIN) => {}
      }
      while let Some(ended) = following.try_join_next() {
        if let Ok((id, last)) = ended {
          known.insert(id, Some(last));
        }
      }
    }
  }
}
