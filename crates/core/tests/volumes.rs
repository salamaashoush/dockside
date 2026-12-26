//! Volume operations against a real engine. Set `DOCKSIDE_TEST_DOCKER` to its
//! socket or URL to run them; without it there is nothing to test against.

use dockside_core::docker::DockerClient;
use dockside_core::files::{FileEntry, FileHost};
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

  let host = |volume: &str| FileHost::Volume {
    docker: docker.clone(),
    name: volume.to_string(),
  };
  let names = |files: Vec<FileEntry>| {
    let mut names: Vec<_> = files.into_iter().map(|file| file.path).collect();
    names.sort();
    names
  };
  let files = host(&source);
  let entries = files.list("/").await.unwrap();
  let link = entries.iter().find(|entry| entry.name == "dlink").unwrap();
  assert!(link.is_dir && link.is_symlink);
  let outside = entries.iter().find(|entry| entry.name == "outside").unwrap();
  assert!(outside.is_broken);
  let root = names(entries);
  assert_eq!(root, ["/blob.bin", "/conf dir", "/dlink", "/outside", "/readme.md"]);
  let nested = names(files.list("/conf dir").await.unwrap());
  assert_eq!(nested, ["/conf dir/app  two.toml"]);
  let text = async |host: &FileHost, path: &str| host.read(path, 1024).await.unwrap().text();
  assert_eq!(text(&files, "/readme.md").await.as_deref(), Some("hello"));
  assert_eq!(text(&files, &nested[0]).await.as_deref(), Some("port = 80"));
  assert_eq!(text(&files, "/blob.bin").await, None);
  assert_eq!(files.resolve("/dlink").await.unwrap(), "/conf dir");
  assert!(files.resolve("/outside").await.is_err());

  let visible = docker.list_containers(true).await.unwrap();
  assert!(visible.iter().all(|c| !c.name.starts_with("dockside-files-")));

  let backup = docker.backup_volume(&source, dir.path()).await.unwrap();
  docker.restore_volume(&restored, &backup).await.unwrap();
  docker.clone_volume(&source, &cloned).await.unwrap();
  for copy in [&restored, &cloned] {
    assert_eq!(names(host(copy).list("/").await.unwrap()), root);
    assert_eq!(text(&host(copy), "/readme.md").await.as_deref(), Some("hello"));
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
