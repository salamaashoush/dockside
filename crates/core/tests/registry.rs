//! Pushing to and pulling from a registry that needs a login, which
//! `docker login` has stored. Set `DOCKSIDE_TEST_DOCKER` to the engine and
//! `DOCKSIDE_TEST_REGISTRY` to the registry's address.

use dockside_core::docker::DockerClient;
use dockside_core::platform::DockerRuntime;

#[tokio::test]
async fn stored_logins_open_private_registries() {
  let address = std::env::var("DOCKSIDE_TEST_DOCKER");
  let registry = std::env::var("DOCKSIDE_TEST_REGISTRY");
  let (Ok(address), Ok(registry)) = (address, registry) else {
    return;
  };
  let mut docker = DockerClient::new(DockerRuntime::custom(&address));
  docker.connect().await.unwrap();
  docker.ensure_image("busybox:stable", None).await.unwrap();
  let repository = format!("{registry}/dockside-test");
  docker.tag_image("busybox:stable", &repository, "1").await.unwrap();

  let wrong = Some(("nobody".to_string(), "wrong".to_string()));
  let refused = docker.push_image_with_progress(&repository, "1", wrong, |_| {}).await;
  assert!(refused.is_err());
  docker
    .push_image_with_progress(&repository, "1", None, |_| {})
    .await
    .unwrap();
  let image = format!("{repository}:1");
  docker.remove_image(&image, true).await.unwrap();
  docker.pull_image(&image, None).await.unwrap();
  docker.remove_image(&image, true).await.unwrap();
}
