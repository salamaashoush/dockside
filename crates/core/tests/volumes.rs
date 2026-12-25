//! Volume operations against a real engine. Set `DOCKSIDE_TEST_DOCKER` to its
//! socket or URL to run them; without it there is nothing to test against.

use dockside_core::docker::DockerClient;
use dockside_core::platform::DockerRuntime;

async fn engine() -> Option<DockerClient> {
  let address = std::env::var("DOCKSIDE_TEST_DOCKER").ok()?;
  let mut docker = DockerClient::new(DockerRuntime::custom(&address));
  docker.connect().await.unwrap();
  Some(docker)
}

/// Fill a volume by restoring an archive built here.
async fn seed(docker: &DockerClient, volume: &str, dir: &std::path::Path) {
  let archive = dir.join("it's a seed;.tar.gz");
  let gz = flate2::write::GzEncoder::new(std::fs::File::create(&archive).unwrap(), flate2::Compression::fast());
  let mut tar = tar::Builder::new(gz);
  let mut add = |path: &str, contents: &[u8]| {
    let mut header = tar::Header::new_gnu();
    header.set_size(contents.len() as u64);
    header.set_mode(0o644);
    tar.append_data(&mut header, path, contents).unwrap();
  };
  add("readme.md", b"hello");
  add("conf dir/app  two.toml", b"port = 80");
  add("blob.bin", &[0, 1, 2, 3]);
  let mut link = |path: &str, target: &str| {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    tar.append_link(&mut header, path, target).unwrap();
  };
  link("dlink", "conf dir");
  link("outside", "/etc/passwd");
  tar.into_inner().unwrap().finish().unwrap();
  docker.restore_volume(volume, &archive).await.unwrap();
}

#[tokio::test]
async fn files_can_be_read_backed_up_restored_and_cloned() {
  let Some(docker) = engine().await else {
    return;
  };
  let dir = tempfile::tempdir().unwrap();
  let [source, restored, cloned] = ["source", "restored", "cloned"].map(|name| format!("dockside-test-{name}"));
  for volume in [&source, &restored, &cloned] {
    docker.remove_volume(volume, true).await.ok();
  }
  seed(&docker, &source, dir.path()).await;

  let names = |files: Vec<dockside_core::files::FileEntry>| files.into_iter().map(|f| f.path).collect::<Vec<_>>();
  let root = names(docker.list_volume_files(&source, "/").await.unwrap());
  assert_eq!(root, ["/conf dir", "/blob.bin", "/dlink", "/outside", "/readme.md"]);
  let nested = names(docker.list_volume_files(&source, "/conf dir").await.unwrap());
  assert_eq!(nested, ["/conf dir/app  two.toml"]);
  assert_eq!(docker.read_volume_file(&source, "/readme.md").await.unwrap(), "hello");
  assert_eq!(docker.read_volume_file(&source, &nested[0]).await.unwrap(), "port = 80");
  assert!(docker.read_volume_file(&source, "/blob.bin").await.is_err());
  assert_eq!(
    docker.resolve_volume_symlink(&source, "/dlink").await.unwrap(),
    "/conf dir"
  );
  assert!(docker.is_volume_directory(&source, "/conf dir").await.unwrap());
  assert!(docker.resolve_volume_symlink(&source, "/outside").await.is_err());

  let visible = docker.list_containers(true).await.unwrap();
  assert!(visible.iter().all(|c| !c.name.starts_with("dockside-files-")));

  let backup = docker.backup_volume(&source, dir.path()).await.unwrap();
  docker.restore_volume(&restored, &backup).await.unwrap();
  docker.clone_volume(&source, &cloned).await.unwrap();
  for copy in [&restored, &cloned] {
    assert_eq!(names(docker.list_volume_files(copy, "/").await.unwrap()), root);
    assert_eq!(docker.read_volume_file(copy, "/readme.md").await.unwrap(), "hello");
  }

  let onto_existing = docker.clone_volume(&source, &cloned).await.unwrap_err();
  assert!(onto_existing.to_string().contains("already exists"));
  assert!(docker.volume_usage().await.unwrap().contains_key(&source));

  let junk = dir.path().join("junk.tar.gz");
  std::fs::write(&junk, "not an archive").unwrap();
  assert!(docker.restore_volume(&restored, &junk).await.is_err());

  for volume in [&source, &restored, &cloned] {
    docker.remove_volume(volume, false).await.unwrap();
  }
}
