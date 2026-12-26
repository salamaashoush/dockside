//! Following the containers of a Compose project. Set `DOCKSIDE_TEST_DOCKER`
//! to the engine's socket.

use std::time::Duration;

use dockside_core::docker::{ContainerCreateConfig, DockerClient};
use dockside_core::platform::DockerRuntime;

#[tokio::test]
async fn logs_go_on_after_a_restart_and_repeat_nothing() {
  let Ok(address) = std::env::var("DOCKSIDE_TEST_DOCKER") else {
    return;
  };
  let mut docker = DockerClient::new(DockerRuntime::custom(&address));
  docker.connect().await.unwrap();
  docker.ensure_image("busybox:stable", None).await.unwrap();
  let project = format!("dockside-logs-{}", std::process::id());
  let mut ids = Vec::new();
  for service in ["one", "two"] {
    let label = |name: &str, value: &str| (format!("com.docker.compose.{name}"), value.to_string());
    let config = ContainerCreateConfig {
      image: "busybox:stable".into(),
      command: Some(["sh", "-c", "date +%s%N; exec sleep 1000"].map(String::from).to_vec()),
      labels: vec![
        label("project", &project),
        label("service", service),
        label("container-number", "1"),
      ],
      ..ContainerCreateConfig::default()
    };
    let id = docker.create_container(config).await.unwrap();
    docker.start_container(&id).await.unwrap();
    ids.push(id);
  }

  let (sender, mut chunks) = tokio::sync::mpsc::channel(64);
  let follow = docker.stream_project_logs(&project, None, 10, sender);
  let check = async {
    let mut lines = Vec::new();
    while lines.len() < 2 {
      lines.push(chunks.recv().await.unwrap());
    }
    let mut sources: Vec<_> = lines.iter().map(|line| line.source.clone().unwrap()).collect();
    sources.sort();
    assert_eq!(sources, ["one".into(), "two".into()]);
    docker.restart_container(&ids[0], 1).await.unwrap();
    let next = chunks.recv().await.unwrap();
    assert_eq!(next.source.as_deref(), Some("one"));
    assert!(!lines.contains(&next));
    let more = tokio::time::timeout(Duration::from_secs(5), chunks.recv()).await;
    assert!(more.is_err(), "{more:?}");
  };
  tokio::select! {
    result = follow => panic!("ended: {result:?}"),
    checked = tokio::time::timeout(Duration::from_secs(40), check) => checked.unwrap(),
  }
  for id in ids {
    docker.remove_container(&id, true).await.unwrap();
  }
}
