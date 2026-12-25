//! Container operations against a real engine. Set `DOCKSIDE_TEST_DOCKER` to
//! its socket or URL to run them; without it there is nothing to test against.

use dockside_core::docker::{ContainerCreateConfig, DockerClient};
use dockside_core::platform::DockerRuntime;

const NAME: &str = "dockside-test-container";

#[tokio::test]
async fn processes_and_files_of_a_container() {
  let Ok(address) = std::env::var("DOCKSIDE_TEST_DOCKER") else {
    return;
  };
  let mut docker = DockerClient::new(DockerRuntime::custom(&address));
  docker.connect().await.unwrap();
  docker.remove_container(NAME, true).await.ok();
  docker.ensure_image("busybox:stable", None).await.unwrap();

  let id = docker
    .create_container(ContainerCreateConfig {
      image: "busybox:stable".to_string(),
      name: Some(NAME.to_string()),
      command: Some(
        ["sh", "-c", "/bin/sleep 1111 & /bin/sleep 2222 & wait"]
          .map(String::from)
          .to_vec(),
      ),
      ..Default::default()
    })
    .await
    .unwrap();
  docker.start_container(&id).await.unwrap();

  let find = |listing: &str, command: &str| -> Option<u32> {
    let line = listing.lines().find(|line| line.trim_end().ends_with(command))?;
    line.split_whitespace().nth(1)?.parse().ok()
  };
  // By path, because busybox runs its own `sleep` without starting anything.
  let started = async {
    loop {
      let listing = docker.get_container_processes(&id).await.unwrap();
      if let (Some(victim), Some(_)) = (find(&listing, "sleep 1111"), find(&listing, "sleep 2222")) {
        return victim;
      }
      tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
  };
  let victim = tokio::time::timeout(std::time::Duration::from_secs(10), started)
    .await
    .unwrap();
  docker.signal_process(victim, "KILL").await.unwrap();
  let listing = docker.get_container_processes(&id).await.unwrap();
  assert_eq!(find(&listing, "sleep 1111"), None, "{listing}");
  assert!(
    find(&listing, "sleep 2222").is_some(),
    "the others keep running: {listing}"
  );
  assert!(docker.signal_process(victim, "KILL").await.is_err());

  let files = docker.list_container_files(&id, "/").await.unwrap();
  assert!(files.iter().any(|file| file.path == "/etc" && file.is_dir));
  let passwd = docker.read_container_file(&id, "/etc/passwd").await.unwrap();
  assert!(passwd.contains("root"));

  docker.remove_container(&id, true).await.unwrap();
}
