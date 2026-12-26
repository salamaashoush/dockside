//! Following everything at once. Set `DOCKSIDE_TEST_DOCKER` to an engine's
//! socket, and `DOCKSIDE_TEST_KUBECONFIG` to the kubeconfig of a cluster where
//! something writes.

use std::time::Duration;

use dockside_core::docker::{ContainerCreateConfig, DockerClient};
use dockside_core::kubernetes::{ClusterSession, KubeClient, PodLogOptions};
use dockside_core::platform::DockerRuntime;

#[tokio::test]
async fn containers_join_when_they_start() {
  let Ok(address) = std::env::var("DOCKSIDE_TEST_DOCKER") else {
    return;
  };
  let mut docker = DockerClient::new(DockerRuntime::custom(&address));
  docker.connect().await.unwrap();
  docker.ensure_image("busybox:stable", None).await.unwrap();
  let name = format!("dockside-all-logs-{}", std::process::id());
  let config = ContainerCreateConfig {
    image: "busybox:stable".into(),
    name: Some(name.clone()),
    command: Some(["sh", "-c", "echo hello; exec sleep 100"].map(String::from).to_vec()),
    ..ContainerCreateConfig::default()
  };
  let (sender, mut chunks) = tokio::sync::mpsc::channel(64);
  let follow = docker.stream_all_logs(5, sender);
  let check = async {
    tokio::time::sleep(Duration::from_secs(1)).await;
    let id = docker.create_container(config).await.unwrap();
    docker.start_container(&id).await.unwrap();
    loop {
      let chunk = chunks.recv().await.unwrap();
      let source = chunk.source.unwrap();
      assert!(!source.starts_with("k8s_"), "{source}");
      if *source == *name {
        assert!(String::from_utf8_lossy(&chunk.bytes).contains("hello"));
        break;
      }
    }
    docker.remove_container(&id, true).await.unwrap();
  };
  tokio::select! {
    result = follow => panic!("ended: {result:?}"),
    checked = tokio::time::timeout(Duration::from_secs(20), check) => checked.unwrap(),
  }
}

#[tokio::test]
async fn pods_of_all_namespaces_are_followed() {
  let Ok(kubeconfig) = std::env::var("DOCKSIDE_TEST_KUBECONFIG") else {
    return;
  };
  let session = ClusterSession {
    kubeconfig: Some(kubeconfig.into()),
    context: None,
  };
  let client = KubeClient::connect_to(&session).await.unwrap();
  let options = PodLogOptions {
    tail_lines: Some(2),
    ..PodLogOptions::default()
  };
  let (sender, mut lines) = tokio::sync::mpsc::channel(64);
  let follow = client.stream_all_pod_logs(None, &options, sender);
  tokio::select! {
    result = follow => panic!("ended: {result:?}"),
    line = tokio::time::timeout(Duration::from_secs(20), lines.recv()) => {
      assert!(line.unwrap().unwrap().source.unwrap().len() > 3);
    }
  }
}
