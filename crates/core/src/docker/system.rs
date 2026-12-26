//! Docker system information from the Docker daemon API

use anyhow::Result;
use bollard::models::SystemInfo;

use super::DockerClient;

/// Information about the Docker host system
#[derive(Debug, Clone)]
pub struct DockerHostInfo {
  /// Hostname of the Docker host
  pub name: String,
  /// Operating system name (e.g., "Arch Linux", "Ubuntu 22.04")
  pub os: String,
  /// Kernel version
  pub kernel: String,
  /// CPU architecture (e.g., "`x86_64`", "aarch64")
  pub arch: String,
  /// Number of CPUs
  pub cpus: u32,
  /// Total memory in bytes
  pub memory: u64,
  /// Docker version
  pub docker_version: String,
  /// Docker API version
  pub api_version: String,
  /// Storage driver (e.g., "overlay2")
  pub storage_driver: String,
  /// Docker root directory (e.g., "/var/lib/docker")
  pub docker_root: String,
  /// Total number of containers
  pub containers_total: u64,
  /// Number of running containers
  pub containers_running: u64,
  /// Number of paused containers
  pub containers_paused: u64,
  /// Number of stopped containers
  pub containers_stopped: u64,
  /// Total number of images
  pub images: u64,
  /// Container runtime (e.g., "containerd", "runc")
  pub runtime: String,
  /// Docker socket path
  pub docker_socket: String,
}

impl DockerHostInfo {
  /// Create `DockerHostInfo` from bollard's `SystemInfo`
  #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
  pub fn from_system_info(info: SystemInfo, socket_path: String) -> Self {
    // Extract API version from server_version if available, otherwise use a default
    let api_version = info.server_version.as_ref().map_or_else(
      || "Unknown".to_string(),
      |v| {
        // Docker server version like "27.0.3" corresponds to API version
        // but we don't have direct API version in SystemInfo
        // We'll use the server version as a fallback
        format!("1.{}", v.split('.').next().unwrap_or("46"))
      },
    );

    Self {
      name: info.name.unwrap_or_else(|| "Docker Host".to_string()),
      os: info.operating_system.unwrap_or_else(|| "Unknown".to_string()),
      kernel: info.kernel_version.unwrap_or_else(|| "Unknown".to_string()),
      arch: info.architecture.unwrap_or_else(|| "Unknown".to_string()),
      cpus: info.ncpu.unwrap_or(0) as u32,
      memory: info.mem_total.unwrap_or(0) as u64,
      docker_version: info.server_version.unwrap_or_else(|| "Unknown".to_string()),
      api_version,
      storage_driver: info.driver.unwrap_or_else(|| "Unknown".to_string()),
      docker_root: info.docker_root_dir.unwrap_or_else(|| "/var/lib/docker".to_string()),
      containers_total: info.containers.unwrap_or(0) as u64,
      containers_running: info.containers_running.unwrap_or(0) as u64,
      containers_paused: info.containers_paused.unwrap_or(0) as u64,
      containers_stopped: info.containers_stopped.unwrap_or(0) as u64,
      images: info.images.unwrap_or(0) as u64,
      runtime: info.default_runtime.unwrap_or_else(|| "runc".to_string()),
      docker_socket: socket_path,
    }
  }

  /// Get memory in gigabytes for display
  #[allow(clippy::cast_precision_loss)]
  pub fn memory_gb(&self) -> f64 {
    self.memory as f64 / (1024.0 * 1024.0 * 1024.0)
  }

  /// Get formatted memory string
  #[allow(clippy::cast_precision_loss)]
  pub fn display_memory(&self) -> String {
    let gb = self.memory_gb();
    if gb >= 1.0 {
      format!("{gb:.1} GB")
    } else {
      let mb = self.memory as f64 / (1024.0 * 1024.0);
      format!("{mb:.0} MB")
    }
  }
}

/// Aggregate disk usage breakdown from `docker system df`.
#[derive(Debug, Clone, Default)]
pub struct DiskUsageSummary {
  pub images_count: usize,
  pub images_active: i64,
  pub images_size: i64,
  pub images_reclaimable: i64,
  pub containers_count: usize,
  pub containers_active: i64,
  pub containers_size: i64,
  pub containers_reclaimable: i64,
  pub volumes_count: usize,
  pub volumes_active: i64,
  pub volumes_size: i64,
  pub volumes_reclaimable: i64,
  pub build_cache_count: usize,
  pub build_cache_size: i64,
  pub build_cache_reclaimable: i64,
}

impl DockerClient {
  /// Get system information from the Docker daemon
  pub async fn get_system_info(&self) -> Result<DockerHostInfo> {
    let docker = self.client()?;
    let info = docker.info().await?;
    let socket_path = self.connection_string();
    Ok(DockerHostInfo::from_system_info(info, socket_path))
  }

  /// Delete everything kept from earlier builds that no build uses now.
  pub async fn clear_build_cache(&self) -> Result<()> {
    let options = bollard::query_parameters::PruneBuildOptionsBuilder::default()
      .all(true)
      .build();
    self.client()?.prune_build(Some(options)).await?;
    Ok(())
  }

  /// Get an aggregated disk usage summary (`docker system df`).
  pub async fn get_disk_usage(&self) -> Result<DiskUsageSummary> {
    use bollard::query_parameters::DataUsageOptions;
    let docker = self.client()?;
    let version = docker.client_version();

    // API 1.52 replaced the per-object lists with server-side aggregates.
    // bollard only models the new shape, so older daemons are read raw.
    if (version.major_version, version.minor_version) < (1, 52) {
      let path = format!("/v{version}/system/df");
      let body = legacy::get(&self.connection_string(), &path).await?;
      let resp: legacy::DataUsage = serde_json::from_slice(&body)?;
      return Ok(resp.summarize());
    }

    let resp = docker.df(None::<DataUsageOptions>).await?;
    let mut sum = DiskUsageSummary::default();
    if let Some(u) = resp.image_usage {
      sum.images_count = count(u.total_count);
      sum.images_active = u.active_count.unwrap_or(0);
      sum.images_size = u.total_size.unwrap_or(0);
      sum.images_reclaimable = u.reclaimable.unwrap_or(0);
    }
    if let Some(u) = resp.container_usage {
      sum.containers_count = count(u.total_count);
      sum.containers_active = u.active_count.unwrap_or(0);
      sum.containers_size = u.total_size.unwrap_or(0);
      sum.containers_reclaimable = u.reclaimable.unwrap_or(0);
    }
    if let Some(u) = resp.volume_usage {
      sum.volumes_count = count(u.total_count);
      sum.volumes_active = u.active_count.unwrap_or(0);
      sum.volumes_size = u.total_size.unwrap_or(0);
      sum.volumes_reclaimable = u.reclaimable.unwrap_or(0);
    }
    if let Some(u) = resp.build_cache_usage {
      sum.build_cache_count = count(u.total_count);
      sum.build_cache_size = u.total_size.unwrap_or(0);
      sum.build_cache_reclaimable = u.reclaimable.unwrap_or(0);
    }
    Ok(sum)
  }
}

fn count(n: Option<i64>) -> usize {
  usize::try_from(n.unwrap_or(0)).unwrap_or(0)
}

/// `GET /system/df` as served by daemons older than API 1.52.
pub(super) use legacy::get as get_raw;

mod legacy {
  use anyhow::{Result, anyhow};
  use bollard::models::{BuildCache, ContainerSummary, ContainerSummaryStateEnum, ImageSummary, Volume};
  use http_body_util::{BodyExt, Empty};
  use hyper::Request;
  use hyper_util::rt::TokioIo;
  use serde::Deserialize;

  use super::DiskUsageSummary;

  #[derive(Debug, Default, Deserialize)]
  #[serde(rename_all = "PascalCase")]
  pub struct DataUsage {
    #[serde(default)]
    pub images: Option<Vec<ImageSummary>>,
    #[serde(default)]
    pub containers: Option<Vec<ContainerSummary>>,
    #[serde(default)]
    pub volumes: Option<Vec<Volume>>,
    #[serde(default)]
    pub build_cache: Option<Vec<BuildCache>>,
  }

  impl DataUsage {
    pub fn summarize(self) -> DiskUsageSummary {
      let mut sum = DiskUsageSummary::default();

      let images = self.images.unwrap_or_default();
      sum.images_count = images.len();
      for img in &images {
        sum.images_size += img.size;
        if img.containers > 0 {
          sum.images_active += 1;
        } else {
          // Reclaimable = size - shared bytes already counted by another image.
          sum.images_reclaimable += img.size.saturating_sub(img.shared_size).max(0);
        }
      }

      let containers = self.containers.unwrap_or_default();
      sum.containers_count = containers.len();
      for c in &containers {
        let size_rw = c.size_rw.unwrap_or(0);
        sum.containers_size += size_rw;
        if matches!(c.state, Some(ContainerSummaryStateEnum::RUNNING)) {
          sum.containers_active += 1;
        } else {
          sum.containers_reclaimable += size_rw;
        }
      }

      let volumes = self.volumes.unwrap_or_default();
      sum.volumes_count = volumes.len();
      for v in &volumes {
        if let Some(usage) = v.usage_data.as_ref() {
          sum.volumes_size += usage.size;
          if usage.ref_count > 0 {
            sum.volumes_active += 1;
          } else {
            sum.volumes_reclaimable += usage.size;
          }
        }
      }

      let cache = self.build_cache.unwrap_or_default();
      sum.build_cache_count = cache.len();
      for entry in &cache {
        let size = entry.size.unwrap_or(0);
        sum.build_cache_size += size;
        if !entry.in_use.unwrap_or(false) {
          sum.build_cache_reclaimable += size;
        }
      }

      sum
    }
  }

  /// Plain HTTP/1 GET against the daemon, over its unix socket or TCP.
  pub async fn get(connection: &str, path: &str) -> Result<bytes::Bytes> {
    let (authority, io) = if let Some(addr) = connection
      .strip_prefix("tcp://")
      .or_else(|| connection.strip_prefix("http://"))
    {
      (addr.to_string(), Io::Tcp(tokio::net::TcpStream::connect(addr).await?))
    } else {
      let socket = connection.strip_prefix("unix://").unwrap_or(connection);
      (
        "docker".to_string(),
        Io::Unix(tokio::net::UnixStream::connect(socket).await?),
      )
    };

    let req = Request::get(path)
      .header(hyper::header::HOST, authority)
      .body(Empty::<bytes::Bytes>::new())?;
    let resp = match io {
      Io::Tcp(s) => send(s, req).await?,
      Io::Unix(s) => send(s, req).await?,
    };
    let status = resp.status();
    let body = resp.into_body().collect().await?.to_bytes();
    if !status.is_success() {
      return Err(anyhow!("{path} returned {status}: {}", String::from_utf8_lossy(&body)));
    }
    Ok(body)
  }

  enum Io {
    Tcp(tokio::net::TcpStream),
    Unix(tokio::net::UnixStream),
  }

  async fn send<S>(stream: S, req: Request<Empty<bytes::Bytes>>) -> Result<hyper::Response<hyper::body::Incoming>>
  where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
  {
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(conn);
    Ok(sender.send_request(req).await?)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn create_test_host_info() -> DockerHostInfo {
    DockerHostInfo {
      name: "test-host".to_string(),
      os: "Arch Linux".to_string(),
      kernel: "6.18.6-arch1-1".to_string(),
      arch: "x86_64".to_string(),
      cpus: 16,
      memory: 32 * 1024 * 1024 * 1024, // 32 GB
      docker_version: "27.0.3".to_string(),
      api_version: "1.46".to_string(),
      storage_driver: "overlay2".to_string(),
      docker_root: "/var/lib/docker".to_string(),
      containers_total: 12,
      containers_running: 5,
      containers_paused: 0,
      containers_stopped: 7,
      images: 47,
      runtime: "runc".to_string(),
      docker_socket: "/var/run/docker.sock".to_string(),
    }
  }

  #[test]
  fn test_memory_gb() {
    let host = create_test_host_info();
    assert!((host.memory_gb() - 32.0).abs() < 0.01);
  }

  #[test]
  fn test_display_memory() {
    let host = create_test_host_info();
    assert_eq!(host.display_memory(), "32.0 GB");

    let small_host = DockerHostInfo {
      memory: 512 * 1024 * 1024, // 512 MB
      ..create_test_host_info()
    };
    assert_eq!(small_host.display_memory(), "512 MB");
  }

  #[test]
  fn test_from_system_info() {
    let info = SystemInfo {
      name: Some("my-host".to_string()),
      operating_system: Some("Ubuntu 22.04".to_string()),
      kernel_version: Some("5.15.0".to_string()),
      architecture: Some("aarch64".to_string()),
      ncpu: Some(8),
      mem_total: Some(16 * 1024 * 1024 * 1024),
      server_version: Some("24.0.0".to_string()),
      driver: Some("overlay2".to_string()),
      docker_root_dir: Some("/var/lib/docker".to_string()),
      containers: Some(10),
      containers_running: Some(3),
      containers_paused: Some(1),
      containers_stopped: Some(6),
      images: Some(25),
      default_runtime: Some("runc".to_string()),
      ..Default::default()
    };

    let host = DockerHostInfo::from_system_info(info, "/var/run/docker.sock".to_string());
    assert_eq!(host.name, "my-host");
    assert_eq!(host.os, "Ubuntu 22.04");
    assert_eq!(host.kernel, "5.15.0");
    assert_eq!(host.arch, "aarch64");
    assert_eq!(host.cpus, 8);
    assert_eq!(host.containers_total, 10);
    assert_eq!(host.containers_running, 3);
    assert_eq!(host.images, 25);
  }

  #[test]
  fn test_from_system_info_defaults() {
    let info = SystemInfo::default();
    let host = DockerHostInfo::from_system_info(info, "/var/run/docker.sock".to_string());
    assert_eq!(host.name, "Docker Host");
    assert_eq!(host.os, "Unknown");
    assert_eq!(host.cpus, 0);
    assert_eq!(host.docker_root, "/var/lib/docker");
  }

  #[test]
  fn legacy_disk_usage_summarizes_per_object_lists() {
    let body = r#"{
      "LayersSize": 300,
      "Images": [
        {"Id":"sha256:a","ParentId":"","RepoTags":["a:1"],"RepoDigests":[],"Created":1,
         "Size":100,"SharedSize":40,"Labels":{},"Containers":1},
        {"Id":"sha256:b","ParentId":"","RepoTags":["b:1"],"RepoDigests":[],"Created":1,
         "Size":200,"SharedSize":50,"Labels":{},"Containers":0}
      ],
      "Containers": [
        {"Id":"c1","State":"running","SizeRw":10},
        {"Id":"c2","State":"exited","SizeRw":7}
      ],
      "Volumes": [
        {"Name":"v1","Driver":"local","Mountpoint":"/m","Labels":{},"Scope":"local","Options":{},
         "UsageData":{"Size":30,"RefCount":1}},
        {"Name":"v2","Driver":"local","Mountpoint":"/m","Labels":{},"Scope":"local","Options":{},
         "UsageData":{"Size":20,"RefCount":0}}
      ],
      "BuildCache": [
        {"ID":"x","Size":5,"InUse":true},
        {"ID":"y","Size":9,"InUse":false}
      ]
    }"#;
    let usage: legacy::DataUsage = serde_json::from_str(body).unwrap();
    let sum = usage.summarize();

    assert_eq!((sum.images_count, sum.images_active), (2, 1));
    assert_eq!((sum.images_size, sum.images_reclaimable), (300, 150));
    assert_eq!((sum.containers_count, sum.containers_active), (2, 1));
    assert_eq!((sum.containers_size, sum.containers_reclaimable), (17, 7));
    assert_eq!((sum.volumes_count, sum.volumes_active), (2, 1));
    assert_eq!((sum.volumes_size, sum.volumes_reclaimable), (50, 20));
    assert_eq!(sum.build_cache_count, 2);
    assert_eq!((sum.build_cache_size, sum.build_cache_reclaimable), (14, 9));
  }
}
