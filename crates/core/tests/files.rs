//! Working with files of containers, volumes and machines. Set
//! `DOCKSIDE_TEST_DOCKER` to the engine's socket and `DOCKSIDE_TEST_MACHINE`
//! to the name of a Colima machine.

use dockside_core::colima::ColimaClient;
use dockside_core::docker::{ContainerCreateConfig, DockerClient, VolumeCreateConfig};
use dockside_core::files::FileHost;
use dockside_core::platform::DockerRuntime;

async fn engine() -> Option<DockerClient> {
  let address = std::env::var("DOCKSIDE_TEST_DOCKER").ok()?;
  let mut docker = DockerClient::new(DockerRuntime::custom(&address));
  docker.connect().await.unwrap();
  Some(docker)
}

/// Do everything there is to do with files in `folder`, which exists.
async fn exercise(host: &FileHost, folder: &str) {
  let at = |name: &str| format!("{}/{name}", folder.trim_end_matches('/'));
  let names = async |folder: &str| {
    let entries = host.list(folder).await.unwrap();
    let mut names: Vec<_> = entries.into_iter().map(|entry| entry.name).collect();
    names.sort();
    names
  };
  let text = async |path: &str| host.read(path, 1 << 20).await.unwrap().text().unwrap();

  let odd = at("it's $HOME; é");
  host.make_folder(&odd).await.unwrap();
  assert!(host.make_folder(&odd).await.is_err());
  let file = format!("{odd}/new file.txt");
  host.write(&file, b"one\n".to_vec()).await.unwrap();
  assert_eq!(text(&file).await, "one\n");
  host.write(&file, b"two".to_vec()).await.unwrap();
  assert_eq!(text(&file).await, "two");
  assert_eq!(names(&odd).await, ["new file.txt"]);
  let entry = host.list(&odd).await.unwrap().remove(0);
  assert_eq!((entry.path.as_str(), entry.size), (file.as_str(), 3));
  assert!(entry.modified.is_some());
  let cut = host.read(&file, 2).await.unwrap();
  assert_eq!((cut.bytes.as_slice(), cut.size, cut.is_cut), (&b"tw"[..], 3, true));

  let local = tempfile::tempdir().unwrap();
  let source = local.path().join("up load");
  std::fs::create_dir_all(source.join("deep")).unwrap();
  let binary: Vec<u8> = (0..=255).cycle().take(300_000).collect();
  std::fs::write(source.join("deep/blob"), &binary).unwrap();
  host.upload(source.clone(), &odd).await.unwrap();
  let moved = format!("{odd}/moved");
  host.rename(&format!("{odd}/up load"), &moved).await.unwrap();
  assert!(host.rename(&file, &moved).await.is_err());
  let back = host.download(&moved, local.path().to_path_buf()).await.unwrap();
  assert_eq!(std::fs::read(back.join("deep/blob")).unwrap(), binary);
  let again = host.download(&moved, local.path().to_path_buf()).await.unwrap();
  assert_ne!(back, again);

  assert!(host.read(&odd, 10).await.is_err());
  assert!(host.read(&at("missing"), 10).await.is_err());
  host.remove(std::slice::from_ref(&odd)).await.unwrap();
  assert!(host.list(&odd).await.is_err());
}

#[tokio::test]
async fn in_a_container() {
  let Some(docker) = engine().await else {
    return;
  };
  docker.ensure_image("busybox:stable", None).await.unwrap();
  let config = ContainerCreateConfig {
    image: "busybox:stable".into(),
    command: Some(vec!["sleep".into(), "1000".into()]),
    ..ContainerCreateConfig::default()
  };
  let id = docker.create_container(config).await.unwrap();
  docker.start_container(&id).await.unwrap();
  let host = FileHost::Container {
    docker: docker.clone(),
    id: id.clone(),
  };
  exercise(&host, "/tmp").await;

  // Files made here belong to whoever owns the folder.
  docker
    .exec_command(&id, vec!["chown", "1234:1234", "/tmp"])
    .await
    .unwrap();
  host.write("/tmp/own", b"x".to_vec()).await.unwrap();
  let owner = docker
    .exec_command(&id, vec!["stat", "-c", "%u:%g %a", "/tmp/own"])
    .await
    .unwrap();
  assert_eq!(owner.trim(), "1234:1234 644");
  docker
    .exec_command(&id, vec!["chmod", "4750", "/tmp/own"])
    .await
    .unwrap();
  host.write("/tmp/own", b"y".to_vec()).await.unwrap();
  let owner = docker
    .exec_command(&id, vec!["stat", "-c", "%u:%g", "/tmp/own"])
    .await
    .unwrap();
  assert_eq!(owner.trim(), "1234:1234");
  assert!(
    host
      .list("/etc")
      .await
      .unwrap()
      .iter()
      .any(|file| file.path == "/etc/passwd")
  );
  assert!(host.read("/dev/null", 10).await.is_err());
  docker.remove_container(&id, true).await.unwrap();
}

#[tokio::test]
async fn in_a_volume() {
  let Some(docker) = engine().await else {
    return;
  };
  let name = "dockside-test-files".to_string();
  docker.remove_volume(&name, true).await.ok();
  let config = VolumeCreateConfig {
    name: name.clone(),
    ..VolumeCreateConfig::default()
  };
  docker.create_volume(config).await.unwrap();
  let host = FileHost::Volume {
    docker: docker.clone(),
    name: name.clone(),
  };
  exercise(&host, "/").await;
  assert_eq!(host.list("/").await.unwrap(), []);
  host.close().await.unwrap();
  docker.remove_volume(&name, true).await.unwrap();
}

#[tokio::test]
async fn in_a_machine() {
  let Ok(name) = std::env::var("DOCKSIDE_TEST_MACHINE") else {
    return;
  };
  let host = FileHost::Machine { name: name.clone() };
  exercise(&host, "/var/tmp").await;
  assert!(ColimaClient::run_command(&name, "ls /var/tmp").is_ok());
}
