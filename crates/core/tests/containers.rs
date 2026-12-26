//! Container operations against a real engine. Set `DOCKSIDE_TEST_DOCKER` to
//! its socket or URL to run them; without it there is nothing to test against.

use dockside_core::docker::{ContainerCreateConfig, DockerClient};
use dockside_core::platform::DockerRuntime;
use dockside_core::processes::Process;

const NAME: &str = "dockside-test-container";

#[tokio::test]
async fn processes_of_a_container() {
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

  let find = |listing: &[Process], command: &str| -> Option<u32> {
    let process = listing.iter().find(|process| process.command.ends_with(command))?;
    Some(process.pid)
  };
  // By path, because busybox runs its own `sleep` without starting anything.
  let started = async {
    loop {
      let listing = docker.list_processes(&id).await.unwrap();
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
  let listing = docker.list_processes(&id).await.unwrap();
  assert_eq!(find(&listing, "sleep 1111"), None, "{listing:?}");
  assert!(
    find(&listing, "sleep 2222").is_some(),
    "the others keep running: {listing:?}"
  );
  assert!(docker.signal_process(victim, "KILL").await.is_err());
  let sleeper = listing.iter().find(|process| process.command.ends_with("sleep 2222"));
  let sleeper = sleeper.unwrap();
  assert_eq!(sleeper.user, "root");
  assert!(sleeper.memory.unwrap() > 0 && sleeper.age.is_some());

  docker.remove_container(&id, true).await.unwrap();
}
