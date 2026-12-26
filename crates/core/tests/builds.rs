//! The history of a real engine. Set `DOCKSIDE_TEST_DOCKER` to its socket or
//! URL. `docker` and its buildx plugin have to be installed.

use dockside_core::docker::{BuildStatus, DockerClient};
use dockside_core::platform::DockerRuntime;

#[tokio::test]
async fn builds_are_remembered_with_why_they_failed() {
  let Ok(address) = std::env::var("DOCKSIDE_TEST_DOCKER") else {
    return;
  };
  let mut docker = DockerClient::new(DockerRuntime::custom(&address));
  docker.connect().await.unwrap();
  let folder = tempfile::tempdir().unwrap();
  let dockerfile = "FROM busybox:stable\nARG WHO\nRUN echo hello $WHO && false\n";
  std::fs::write(folder.path().join("Dockerfile"), dockerfile).unwrap();
  let arguments = vec![("WHO".to_string(), "you".to_string())];
  let built = docker
    .build_image_with_progress(
      folder.path(),
      "Dockerfile",
      "dockside-test:history",
      arguments,
      None,
      None,
      true,
      false,
      |_| {},
    )
    .await;
  assert!(built.is_err());

  let build = docker.list_builds().await.unwrap().remove(0);
  assert_eq!(build.status, BuildStatus::Failed);
  assert!(build.seconds().is_some());
  let details = docker.inspect_build(&build.id).await.unwrap();
  assert!(details.error.unwrap().contains("exit code: 1"));
  assert!(details.error_source.contains(">>> RUN echo hello"));
  assert_eq!(details.arguments, [("WHO".to_string(), "you".to_string())]);
  let failed = details.steps.iter().find(|step| step.error.is_some()).unwrap();
  assert_eq!(failed.output, "hello you");
  assert!(docker.build_log(&build.id).await.unwrap().contains("hello you"));

  docker.remove_build(&build.id).await.unwrap();
  let builds = docker.list_builds().await.unwrap();
  assert!(builds.iter().all(|other| other.id != build.id));
}
