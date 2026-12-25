//! Image operations against a real engine. Set `DOCKSIDE_TEST_DOCKER` to its
//! socket or URL to run them; without it there is nothing to test against.

use dockside_core::docker::DockerClient;
use dockside_core::platform::DockerRuntime;

const BUILT: &str = "dockside-test-build:1";

async fn engine() -> Option<DockerClient> {
  let address = std::env::var("DOCKSIDE_TEST_DOCKER").ok()?;
  let mut docker = DockerClient::new(DockerRuntime::custom(&address));
  docker.connect().await.unwrap();
  Some(docker)
}

async fn tags(docker: &DockerClient) -> Vec<String> {
  let images = docker.list_images(false).await.unwrap();
  images.into_iter().flat_map(|image| image.repo_tags).collect()
}

#[tokio::test]
async fn images_are_pulled_built_saved_and_loaded() {
  let Some(docker) = engine().await else {
    return;
  };
  docker.remove_image(BUILT, true).await.ok();
  docker.remove_image("busybox:1", true).await.ok();

  docker.pull_image("busybox:1", None).await.unwrap();
  assert!(tags(&docker).await.contains(&"busybox:1".to_string()));

  let dir = tempfile::tempdir().unwrap();
  let context = dir.path().join("my app");
  std::fs::create_dir(&context).unwrap();
  std::fs::write(context.join(".dockerignore"), "secret.env\n").unwrap();
  std::fs::write(context.join("secret.env"), "TOKEN=example").unwrap();
  std::fs::write(
    context.join("Dockerfile"),
    "FROM busybox:1\nARG GREETING\nCOPY . /app\nRUN test ! -e /app/secret.env && echo \"$GREETING\" > /greeting\n",
  )
  .unwrap();
  let build_args = vec![("GREETING".to_string(), "hello there".to_string())];
  let mut output = String::new();
  docker
    .build_image_with_progress(
      &context,
      "Dockerfile",
      BUILT,
      build_args.clone(),
      None,
      None,
      false,
      false,
      |event| output.push_str(&event.stream),
    )
    .await
    .unwrap();
  assert!(
    output.contains("secret.env"),
    "the build's steps are reported: {output}"
  );
  assert!(tags(&docker).await.contains(&BUILT.to_string()));

  std::fs::write(context.join("Dockerfile"), "FROM busybox:1\nRUN exit 7\n").unwrap();
  let failed = docker
    .build_image_with_progress(
      &context,
      "Dockerfile",
      BUILT,
      build_args,
      None,
      None,
      false,
      false,
      |_| {},
    )
    .await;
  assert!(failed.is_err());

  let archive = dir.path().join("image.tar");
  docker.save_image(BUILT, &archive, |_| {}).await.unwrap();
  docker.remove_image(BUILT, true).await.unwrap();
  docker.load_image(&archive, |_| {}).await.unwrap();
  assert!(tags(&docker).await.contains(&BUILT.to_string()));

  let missing = dir.path().join("missing.tar");
  assert!(
    docker
      .save_image("dockside-test-missing:1", &missing, |_| {})
      .await
      .is_err()
  );
  assert_eq!(
    std::fs::read_dir(dir.path()).unwrap().count(),
    2,
    "nothing half written is left"
  );

  docker.remove_image(BUILT, true).await.unwrap();
}
