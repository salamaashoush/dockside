use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use bollard::models::{ContainerCreateBody, HostConfig};
use bollard::query_parameters::{
  CreateContainerOptions, CreateImageOptions, DownloadFromContainerOptions, InspectContainerOptions,
  InspectImageOptions, ListVolumesOptions, LogsOptions, RemoveContainerOptions, RemoveVolumeOptions,
  StartContainerOptions, UploadToContainerOptions, WaitContainerOptions,
};
use flate2::Compression;
use flate2::write::GzEncoder;
use futures::{StreamExt, TryStreamExt};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::DockerClient;
use crate::files::FileEntry;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeInfo {
  pub name: String,
  pub driver: String,
  pub mountpoint: String,
  pub created: Option<Timestamp>,
  pub labels: HashMap<String, String>,
  pub scope: String,
  pub status: Option<HashMap<String, String>>,
  pub usage_data: Option<VolumeUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeUsage {
  pub size: i64,
  pub ref_count: i64,
}

impl VolumeInfo {
  pub fn display_size(&self) -> String {
    self.usage_data.as_ref().map_or_else(
      || "Unknown".to_string(),
      |u| bytesize::ByteSize(u64::try_from(u.size).unwrap_or(0)).to_string(),
    )
  }

  pub fn is_in_use(&self) -> bool {
    self.usage_data.as_ref().is_some_and(|u| u.ref_count > 0)
  }
}

#[derive(Debug, Clone, Default)]
pub struct VolumeCreateConfig {
  /// Made up by the engine when empty.
  pub name: String,
  /// The engine's own when empty.
  pub driver: String,
  pub labels: Vec<(String, String)>,
  /// Meant for the driver.
  pub options: Vec<(String, String)>,
}

impl DockerClient {
  pub async fn list_volumes(&self) -> Result<Vec<VolumeInfo>> {
    let docker = self.client()?;

    let options = ListVolumesOptions { ..Default::default() };

    let response = docker.list_volumes(Some(options)).await?;

    let volumes = response.volumes.unwrap_or_default();
    let mut result = Vec::new();

    for volume in volumes {
      let created = volume.created_at.as_ref().and_then(|s| crate::time::parse(s));

      let usage_data = volume.usage_data.map(|u| VolumeUsage {
        size: u.size,
        ref_count: u.ref_count,
      });

      result.push(VolumeInfo {
        name: volume.name,
        driver: volume.driver,
        mountpoint: volume.mountpoint,
        created,
        labels: volume.labels,
        scope: volume.scope.map(|s| format!("{s:?}")).unwrap_or_default(),
        status: None,
        usage_data,
      });
    }

    result.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(result)
  }

  pub async fn remove_volume(&self, name: &str, force: bool) -> Result<()> {
    let docker = self.client()?;
    // A volume can't be removed while its files are open.
    self.close_volume_files(name).await.ok();
    docker.remove_volume(name, Some(RemoveVolumeOptions { force })).await?;
    Ok(())
  }

  pub async fn create_volume(&self, config: VolumeCreateConfig) -> Result<VolumeInfo> {
    let docker = self.client()?;
    let config = bollard::models::VolumeCreateRequest {
      name: Some(config.name).filter(|name| !name.is_empty()),
      driver: Some(config.driver).filter(|driver| !driver.is_empty()),
      driver_opts: Some(config.options.into_iter().collect()),
      labels: Some(config.labels.into_iter().collect()),
      ..Default::default()
    };

    let volume = docker.create_volume(config).await?;
    let created = volume.created_at.as_ref().and_then(|s| crate::time::parse(s));

    Ok(VolumeInfo {
      name: volume.name,
      driver: volume.driver,
      mountpoint: volume.mountpoint,
      created,
      labels: volume.labels,
      scope: volume.scope.map(|s| format!("{s:?}")).unwrap_or_default(),
      status: None,
      usage_data: None,
    })
  }
}

/// Marks containers Dockside runs for itself, so that lists leave them out.
pub(super) const HELPER_LABEL: &str = "dev.dockside.helper";
const HELPER_IMAGE: &str = "busybox:stable";
/// Where a helper container sees the volume.
const MOUNT: &str = "/data";
/// A helper that nothing closed, because Dockside quit, goes away by itself
/// after this long. Reading files later starts another.
const HELPER_LIFETIME: &str = "300";

fn helper_name(volume: &str) -> String {
  format!("dockside-files-{volume}")
}

/// Where the helper container sees `path` of the volume.
fn mounted(path: &str) -> String {
  format!("{MOUNT}/{}", path.trim_start_matches('/'))
}

/// The path within the volume of something the helper container sees.
fn unmounted(path: &str) -> Option<String> {
  match path.strip_prefix(MOUNT)? {
    "" => Some("/".to_string()),
    inner if inner.starts_with('/') => Some(inner.to_string()),
    _ => None,
  }
}

/// Docker can't look into a volume by itself, so files are reached through a
/// container that mounts it.
impl DockerClient {
  async fn ensure_helper_image(&self) -> Result<()> {
    let docker = self.client()?;
    if docker
      .inspect_image(HELPER_IMAGE, None::<InspectImageOptions>)
      .await
      .is_ok()
    {
      return Ok(());
    }
    let options = CreateImageOptions {
      from_image: Some(HELPER_IMAGE.to_string()),
      ..Default::default()
    };
    docker
      .create_image(Some(options), None, None)
      .try_for_each(|_| async { Ok(()) })
      .await
      .with_context(|| format!("Pulling {HELPER_IMAGE}, which Dockside uses to reach volumes"))
  }

  /// A named helper is meant to be found again, and removes itself at its end.
  async fn create_helper(&self, name: Option<String>, binds: Vec<String>, cmd: &[&str]) -> Result<String> {
    self.ensure_helper_image().await?;
    let config = ContainerCreateBody {
      image: Some(HELPER_IMAGE.to_string()),
      cmd: Some(cmd.iter().map(ToString::to_string).collect()),
      labels: Some(HashMap::from([(HELPER_LABEL.to_string(), "true".to_string())])),
      network_disabled: Some(true),
      host_config: Some(HostConfig {
        binds: Some(binds),
        init: Some(true),
        auto_remove: Some(name.is_some()),
        ..Default::default()
      }),
      ..Default::default()
    };
    let options = CreateContainerOptions {
      name,
      ..Default::default()
    };
    Ok(self.client()?.create_container(Some(options), config).await?.id)
  }

  async fn remove_helper(&self, id: &str) -> Result<()> {
    let options = RemoveContainerOptions {
      force: true,
      ..Default::default()
    };
    self.client()?.remove_container(id, Some(options)).await?;
    Ok(())
  }

  /// Run a command to its end. Fails when the command does.
  async fn run_helper(&self, binds: Vec<String>, cmd: &[&str]) -> Result<()> {
    let id = self.create_helper(None, binds, cmd).await?;
    let result = self.wait_for_helper(&id).await;
    self.remove_helper(&id).await.ok();
    result
  }

  /// Signal a process of a container by the number [`get_container_processes`]
  /// reports, which is the engine's own and means nothing inside the
  /// container.
  ///
  /// [`get_container_processes`]: Self::get_container_processes
  pub async fn signal_process(&self, pid: u32, signal: &str) -> Result<()> {
    self.ensure_helper_image().await?;
    let config = ContainerCreateBody {
      image: Some(HELPER_IMAGE.to_string()),
      cmd: Some(vec!["kill".into(), format!("-{signal}"), pid.to_string()]),
      labels: Some(HashMap::from([(HELPER_LABEL.to_string(), "true".to_string())])),
      network_disabled: Some(true),
      host_config: Some(HostConfig {
        pid_mode: Some("host".to_string()),
        ..Default::default()
      }),
      ..Default::default()
    };
    let id = self
      .client()?
      .create_container(None::<CreateContainerOptions>, config)
      .await?
      .id;
    let result = self.wait_for_helper(&id).await;
    self.remove_helper(&id).await.ok();
    result
  }

  async fn wait_for_helper(&self, id: &str) -> Result<()> {
    let docker = self.client()?;
    docker.start_container(id, None::<StartContainerOptions>).await?;
    let mut exit = docker.wait_container(id, None::<WaitContainerOptions>);
    let failure = match exit.next().await {
      Some(Ok(_)) => return Ok(()),
      Some(Err(err)) => err.to_string(),
      None => "Docker stopped reporting on it".to_string(),
    };
    let options = LogsOptions {
      stdout: true,
      stderr: true,
      ..Default::default()
    };
    let output: String = docker
      .logs(id, Some(options))
      .filter_map(|line| async { line.ok().map(|line| line.to_string()) })
      .collect()
      .await;
    match output.trim() {
      "" => bail!("{failure}"),
      output => bail!("{output}"),
    }
  }

  /// A running container that has the volume mounted, for reading its files.
  /// It is kept between calls; [`close_volume_files`](Self::close_volume_files)
  /// removes it.
  async fn volume_helper(&self, volume: &str) -> Result<String> {
    let docker = self.client()?;
    let name = helper_name(volume);
    if let Ok(existing) = docker.inspect_container(&name, None::<InspectContainerOptions>).await {
      if existing.state.and_then(|state| state.running) == Some(true) {
        return Ok(name);
      }
      self.remove_helper(&name).await.ok();
    }
    self
      .create_helper(
        Some(name.clone()),
        vec![format!("{volume}:{MOUNT}:ro")],
        &["sleep", HELPER_LIFETIME],
      )
      .await?;
    docker.start_container(&name, None::<StartContainerOptions>).await?;
    Ok(name)
  }

  /// Let go of a volume whose files were being read.
  pub async fn close_volume_files(&self, volume: &str) -> Result<()> {
    self.remove_helper(&helper_name(volume)).await
  }

  pub async fn list_volume_files(&self, volume: &str, path: &str) -> Result<Vec<FileEntry>> {
    let helper = self.volume_helper(volume).await?;
    let mut entries = self.list_container_files(&helper, &mounted(path)).await?;
    for entry in &mut entries {
      entry.path = unmounted(&entry.path).unwrap_or_default();
    }
    Ok(entries)
  }

  pub async fn read_volume_file(&self, volume: &str, path: &str) -> Result<String> {
    let helper = self.volume_helper(volume).await?;
    self.read_container_file(&helper, &mounted(path)).await
  }

  /// The target of a link, as a path within the volume.
  pub async fn resolve_volume_symlink(&self, volume: &str, path: &str) -> Result<String> {
    let helper = self.volume_helper(volume).await?;
    let target = self.resolve_symlink(&helper, &mounted(path)).await?;
    unmounted(&target).with_context(|| format!("The link points outside the volume, to {target}"))
  }

  pub async fn is_volume_directory(&self, volume: &str, path: &str) -> Result<bool> {
    let helper = self.volume_helper(volume).await?;
    self.is_directory(&helper, &mounted(path)).await
  }

  /// Write everything in the volume to a new `.tar.gz` in `dest_dir` and
  /// return its path.
  pub async fn backup_volume(&self, volume: &str, dest_dir: &Path) -> Result<PathBuf> {
    if !dest_dir.is_dir() {
      bail!("{} is not a folder", dest_dir.display());
    }
    let timestamp = Timestamp::now().strftime("%Y%m%dT%H%M%SZ");
    let archive = dest_dir.join(format!("{volume}-{timestamp}.tar.gz"));
    // Named as incomplete until it isn't.
    let partial = archive.with_extension("gz.part");

    let id = self
      .create_helper(None, vec![format!("{volume}:{MOUNT}:ro")], &["true"])
      .await?;
    let written = self.download_compressed(&id, &partial).await;
    self.remove_helper(&id).await.ok();
    if let Err(err) = written {
      std::fs::remove_file(&partial).ok();
      return Err(err);
    }
    std::fs::rename(&partial, &archive)?;
    Ok(archive)
  }

  async fn download_compressed(&self, container: &str, to: &Path) -> Result<()> {
    let options = DownloadFromContainerOptions {
      path: format!("{MOUNT}/."),
    };
    let mut archive = self.client()?.download_from_container(container, Some(options));
    let file = std::fs::File::create_new(to).with_context(|| format!("Creating {}", to.display()))?;
    let (chunks, mut received) = tokio::sync::mpsc::channel::<bytes::Bytes>(16);
    let writer = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
      let mut encoder = GzEncoder::new(std::io::BufWriter::new(file), Compression::default());
      while let Some(chunk) = received.blocking_recv() {
        encoder.write_all(&chunk)?;
      }
      encoder.finish()?.flush()
    });
    let mut failure = None;
    while let Some(chunk) = archive.next().await {
      match chunk {
        Ok(chunk) => {
          if chunks.send(chunk).await.is_err() {
            // The writer has stopped, and says why below.
            break;
          }
        }
        Err(err) => {
          failure = Some(err);
          break;
        }
      }
    }
    drop(chunks);
    writer.await?.with_context(|| format!("Writing {}", to.display()))?;
    failure.map_or(Ok(()), |err| Err(err.into()))
  }

  /// Unpack an archive into the volume. Files that are not in the archive
  /// stay as they are.
  pub async fn restore_volume(&self, volume: &str, archive: &Path) -> Result<()> {
    let file = tokio::fs::File::open(archive)
      .await
      .with_context(|| format!("Opening {}", archive.display()))?;
    let id = self
      .create_helper(None, vec![format!("{volume}:{MOUNT}")], &["true"])
      .await?;
    let options = UploadToContainerOptions {
      path: MOUNT.to_string(),
      ..Default::default()
    };
    let result = self
      .client()?
      .upload_to_container(&id, Some(options), bollard::body_try_stream(super::file_chunks(file)))
      .await;
    self.remove_helper(&id).await.ok();
    result.with_context(|| format!("Unpacking {}", archive.display()))
  }

  /// Create `target` with the contents of `source`.
  pub async fn clone_volume(&self, source: &str, target: &str) -> Result<VolumeInfo> {
    // Creating a volume that exists returns the existing one.
    if self.client()?.inspect_volume(target).await.is_ok() {
      bail!("A volume named {target} already exists");
    }
    let created = self
      .create_volume(VolumeCreateConfig {
        name: target.to_string(),
        ..VolumeCreateConfig::default()
      })
      .await?;
    let binds = vec![format!("{source}:/from:ro"), format!("{target}:/to")];
    if let Err(err) = self.run_helper(binds, &["cp", "-a", "/from/.", "/to/"]).await {
      self.remove_volume(target, true).await.ok();
      return Err(err);
    }
    Ok(created)
  }

  /// What each volume takes up and how many containers use it. The engine
  /// measures every volume to answer, which can take a while.
  pub async fn volume_usage(&self) -> Result<HashMap<String, VolumeUsage>> {
    let version = self.client()?.client_version();
    let path = format!("/v{version}/system/df?type=volume&verbose=1");
    let body = super::system::get_raw(&self.connection_string(), &path).await?;
    parse_usage(&body)
  }
}

fn parse_usage(body: &[u8]) -> Result<HashMap<String, VolumeUsage>> {
  #[derive(Default, Deserialize)]
  #[serde(rename_all = "PascalCase", default)]
  struct Report {
    /// Where engines before API 1.52 put the volumes.
    volumes: Option<Vec<bollard::models::Volume>>,
    volume_usage: Option<Items>,
  }
  #[derive(Default, Deserialize)]
  #[serde(rename_all = "PascalCase", default)]
  struct Items {
    items: Option<Vec<bollard::models::Volume>>,
  }
  let report: Report = serde_json::from_slice(body)?;
  Ok(
    report
      .volume_usage
      .and_then(|usage| usage.items)
      .or(report.volumes)
      .unwrap_or_default()
      .into_iter()
      .filter_map(|volume| {
        let usage = volume.usage_data?;
        Some((
          volume.name,
          VolumeUsage {
            size: usage.size,
            ref_count: usage.ref_count,
          },
        ))
      })
      .collect(),
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn test_volume_info_display_size() {
    // With usage data
    let volume = VolumeInfo {
      name: "my-volume".to_string(),
      driver: "local".to_string(),
      mountpoint: "/var/lib/docker/volumes/my-volume/_data".to_string(),
      created: None,
      labels: HashMap::new(),
      scope: "local".to_string(),
      status: None,
      usage_data: Some(VolumeUsage {
        size: 1024 * 1024 * 100, // 100 MiB
        ref_count: 1,
      }),
    };
    assert_eq!(volume.display_size(), "100.0 MiB");

    // Without usage data
    let no_usage = VolumeInfo {
      usage_data: None,
      ..volume.clone()
    };
    assert_eq!(no_usage.display_size(), "Unknown");
  }

  #[test]
  fn test_volume_info_is_in_use() {
    // In use (ref_count > 0)
    let in_use = VolumeInfo {
      name: "used-volume".to_string(),
      driver: "local".to_string(),
      mountpoint: "/data".to_string(),
      created: None,
      labels: HashMap::new(),
      scope: "local".to_string(),
      status: None,
      usage_data: Some(VolumeUsage {
        size: 1000,
        ref_count: 2,
      }),
    };
    assert!(in_use.is_in_use());

    // Not in use (ref_count == 0)
    let not_in_use = VolumeInfo {
      usage_data: Some(VolumeUsage {
        size: 1000,
        ref_count: 0,
      }),
      ..in_use.clone()
    };
    assert!(!not_in_use.is_in_use());

    // No usage data
    let no_usage = VolumeInfo {
      usage_data: None,
      ..in_use.clone()
    };
    assert!(!no_usage.is_in_use());
  }

  #[test]
  fn test_volume_usage() {
    let usage = VolumeUsage {
      size: 1024 * 1024 * 50,
      ref_count: 3,
    };
    assert_eq!(usage.size, 1024 * 1024 * 50);
    assert_eq!(usage.ref_count, 3);
  }

  #[test]
  fn volume_paths_survive_the_round_trip() {
    for path in ["/", "/readme.md", "/data/conf dir/app.toml"] {
      assert_eq!(
        unmounted(&mounted(path)).unwrap().trim_end_matches('/'),
        path.trim_end_matches('/')
      );
    }
    assert_eq!(mounted("/readme.md"), "/data/readme.md");
    assert_eq!(unmounted("/data").as_deref(), Some("/"));
    assert_eq!(unmounted("/etc/passwd"), None);
    assert_eq!(unmounted("/database"), None);
  }

  #[test]
  fn usage_is_read_from_old_and_new_engines() {
    let volume = r#"{"Name":"appdata","Driver":"local","Mountpoint":"/m","Labels":{},"Options":{},"Scope":"local","UsageData":{"RefCount":2,"Size":307241}}"#;
    let old = format!(r#"{{"Volumes":[{volume}]}}"#);
    let new = format!(r#"{{"VolumeUsage":{{"Items":[{volume}],"TotalSize":307241}}}}"#);
    for body in [old, new] {
      let usage = parse_usage(body.as_bytes()).unwrap();
      assert_eq!((usage["appdata"].size, usage["appdata"].ref_count), (307_241, 2));
    }
    assert!(parse_usage(br#"{"VolumeUsage":{}}"#).unwrap().is_empty());
  }
}
