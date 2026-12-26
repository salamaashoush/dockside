//! Docker client with cross-platform runtime support

use anyhow::{Result, anyhow};
use bollard::Docker;
use std::path::Path;

use crate::platform::DockerRuntime;

/// Docker client with support for multiple runtime configurations. Cloning
/// shares the connection.
#[derive(Clone)]
pub struct DockerClient {
  inner: Option<Docker>,
  runtime: DockerRuntime,
}

impl DockerClient {
  /// Create a new Docker client with a specific runtime configuration
  pub fn new(runtime: DockerRuntime) -> Self {
    Self { inner: None, runtime }
  }

  /// Create a new Docker client with a custom socket path
  /// Kept for backward compatibility
  pub fn from_socket_path(socket_path: String) -> Self {
    Self::new(DockerRuntime::Custom {
      connection_string: socket_path,
    })
  }

  /// Create a new Docker client from a Colima profile
  /// Kept for backward compatibility
  pub fn from_colima(profile: Option<&str>) -> Self {
    Self::new(DockerRuntime::Colima {
      profile: profile.unwrap_or("default").to_string(),
    })
  }

  /// Create a Docker client with native Docker socket
  pub fn native() -> Self {
    Self::new(DockerRuntime::native_default())
  }

  /// Create a Docker client for WSL2 Docker
  #[cfg(target_os = "windows")]
  pub fn wsl2(distro: String, port: u16) -> Self {
    Self::new(DockerRuntime::Wsl2Docker { distro, port })
  }

  /// Get the current runtime configuration
  pub const fn runtime(&self) -> &DockerRuntime {
    &self.runtime
  }

  /// Connect to the Docker daemon
  pub async fn connect(&mut self) -> Result<()> {
    let docker = match &self.runtime {
      DockerRuntime::Wsl2Docker { distro: _, port } => {
        // Connect via HTTP/TCP to Docker in WSL2
        let addr = format!("http://localhost:{port}");
        Docker::connect_with_http(&addr, 120, bollard::API_DEFAULT_VERSION)
          .map_err(|e| anyhow!("Failed to connect to Docker at {addr}: {e}"))?
      }
      DockerRuntime::Custom { connection_string } => {
        if connection_string.starts_with("http://") || connection_string.starts_with("tcp://") {
          // HTTP/TCP connection
          let addr = connection_string.replace("tcp://", "http://");
          Docker::connect_with_http(&addr, 120, bollard::API_DEFAULT_VERSION)
            .map_err(|e| anyhow!("Failed to connect to Docker at {connection_string}: {e}"))?
        } else {
          // Unix socket connection
          if !Path::new(connection_string).exists() {
            return Err(anyhow!(
              "Docker socket not found at {connection_string}. Is Docker running?"
            ));
          }
          Docker::connect_with_socket(connection_string, 120, bollard::API_DEFAULT_VERSION)
            .map_err(|e| anyhow!("Failed to connect to Docker at {connection_string}: {e}"))?
        }
      }
      // All other runtime types use Unix sockets
      runtime => {
        let socket_path = runtime.connection_string();
        if !Path::new(&socket_path).exists() {
          return Err(anyhow!(
            "Docker socket not found at {socket_path}. {}",
            self.not_running_hint()
          ));
        }
        Docker::connect_with_socket(&socket_path, 120, bollard::API_DEFAULT_VERSION)
          .map_err(|e| anyhow!("Failed to connect to Docker at {socket_path}: {e}"))?
      }
    };

    // Also shows that the engine answers. It has to be the first request: an
    // older engine rejects any other until the API version is one it knows.
    let docker = docker
      .negotiate_version()
      .await
      .map_err(|e| anyhow!("Failed to connect to Docker: {e}. {}", self.not_running_hint()))?;

    self.inner = Some(docker);
    Ok(())
  }

  /// Get a hint message for when Docker is not running
  fn not_running_hint(&self) -> &'static str {
    match &self.runtime {
      DockerRuntime::Colima { .. } => "Is Colima running?",
      DockerRuntime::Wsl2Docker { .. } => "Is Docker running in WSL2?",
      DockerRuntime::NativeDocker { .. } | DockerRuntime::RootlessDocker { .. } => "Is Docker daemon running?",
      DockerRuntime::Custom { .. } => "Is Docker running?",
    }
  }

  /// This engine's address as other tools expect it in `DOCKER_HOST`.
  pub fn docker_host(&self) -> String {
    let address = self.connection_string();
    if let Some(authority) = address.strip_prefix("http://") {
      format!("tcp://{authority}")
    } else if address.contains("://") {
      address
    } else {
      format!("unix://{address}")
    }
  }

  /// The `docker` command, aimed at this engine rather than at whichever
  /// context is active in the user's shell.
  pub fn cli(&self) -> std::process::Command {
    let mut docker = crate::process::docker_cmd();
    docker
      .env("DOCKER_HOST", self.docker_host())
      .env_remove("DOCKER_CONTEXT");
    docker
  }

  /// Docker Compose, aimed at this engine.
  pub fn compose(&self) -> Result<std::process::Command> {
    self
      .plugin("docker-compose")
      .ok_or_else(|| anyhow!("Docker Compose isn't installed"))
  }

  pub fn buildx(&self) -> Result<std::process::Command> {
    self
      .plugin("docker-buildx")
      .ok_or_else(|| anyhow!("The buildx plugin of Docker isn't installed"))
  }

  /// A plugin of `docker` that also runs by itself, which works where
  /// `docker` hasn't been told where plugins are, as after installing both
  /// with Homebrew.
  fn plugin(&self, name: &str) -> Option<std::process::Command> {
    let home = dirs::home_dir().unwrap_or_default().join(".docker/cli-plugins");
    let folders = [
      home.as_path(),
      Path::new("/opt/homebrew/lib/docker/cli-plugins"),
      Path::new("/usr/local/lib/docker/cli-plugins"),
      Path::new("/usr/local/libexec/docker/cli-plugins"),
      Path::new("/usr/lib/docker/cli-plugins"),
      Path::new("/usr/libexec/docker/cli-plugins"),
    ];
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let program = folders
      .iter()
      .map(|folder| folder.join(&file))
      .find(|path| path.exists())
      .or_else(|| crate::process::find_binary(name))?;
    let mut plugin = std::process::Command::new(program);
    plugin
      .env("DOCKER_HOST", self.docker_host())
      .env_remove("DOCKER_CONTEXT");
    Some(plugin)
  }

  /// Get the inner Docker client
  pub fn client(&self) -> Result<&Docker> {
    self.inner.as_ref().ok_or_else(|| anyhow!("Not connected to Docker"))
  }

  /// Whether the engine answers.
  pub async fn ping(&self) -> bool {
    match self.client() {
      Ok(docker) => docker.ping().await.is_ok(),
      Err(_) => false,
    }
  }

  /// Check if the client is connected
  pub const fn is_connected(&self) -> bool {
    self.inner.is_some()
  }

  /// Get a display name for the current connection
  pub fn display_name(&self) -> String {
    self.runtime.display_name()
  }

  /// Get the connection string (socket path or HTTP URL)
  pub fn connection_string(&self) -> String {
    self.runtime.connection_string()
  }
}

impl Default for DockerClient {
  fn default() -> Self {
    Self::new(DockerRuntime::default())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn other_tools_are_given_an_address_they_understand() {
    for (address, expected) in [
      ("/var/run/docker.sock", "unix:///var/run/docker.sock"),
      ("http://localhost:2375", "tcp://localhost:2375"),
      ("tcp://localhost:2375", "tcp://localhost:2375"),
    ] {
      let client = DockerClient::new(DockerRuntime::custom(address));
      assert_eq!(client.docker_host(), expected);
    }
  }

  #[test]
  fn test_docker_client_from_colima() {
    let client = DockerClient::from_colima(None);
    assert!(matches!(
        client.runtime(),
        DockerRuntime::Colima { profile } if profile == "default"
    ));
  }

  #[test]
  fn test_docker_client_from_colima_profile() {
    let client = DockerClient::from_colima(Some("dev"));
    assert!(matches!(
        client.runtime(),
        DockerRuntime::Colima { profile } if profile == "dev"
    ));
  }

  #[test]
  fn test_docker_client_from_socket_path() {
    let client = DockerClient::from_socket_path("/custom/docker.sock".to_string());
    assert!(matches!(
        client.runtime(),
        DockerRuntime::Custom { connection_string } if connection_string == "/custom/docker.sock"
    ));
  }

  #[test]
  fn test_docker_client_native() {
    let client = DockerClient::native();
    assert!(matches!(client.runtime(), DockerRuntime::NativeDocker { .. }));
  }

  #[test]
  fn test_docker_client_not_connected_by_default() {
    let client = DockerClient::default();
    assert!(!client.is_connected());
    assert!(client.client().is_err());
  }

  #[test]
  fn test_docker_client_display_name() {
    let client = DockerClient::from_colima(None);
    assert_eq!(client.display_name(), "Colima");

    let client = DockerClient::from_colima(Some("dev"));
    assert_eq!(client.display_name(), "Colima (dev)");

    let client = DockerClient::native();
    assert_eq!(client.display_name(), "Docker");
  }

  /// Answers like an engine whose newest API is 1.54: only unversioned
  /// requests and versions up to that one are accepted.
  #[cfg(unix)]
  async fn serve_older_engine(listener: tokio::net::UnixListener) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    loop {
      let Ok((mut stream, _)) = listener.accept().await else {
        return;
      };
      tokio::spawn(async move {
        let mut request = vec![0; 4096];
        let read = stream.read(&mut request).await.unwrap_or(0);
        let request = String::from_utf8_lossy(&request[..read]).into_owned();
        let path = request.split_whitespace().nth(1).unwrap_or_default();
        let (status, body) = if path.contains("/v1.") && !path.contains("/v1.54/") {
          ("400 Bad Request", r#"{"message":"client version is too new"}"#)
        } else if path.ends_with("/version") {
          ("200 OK", r#"{"ApiVersion":"1.54","Version":"29.0.0"}"#)
        } else {
          ("200 OK", "{}")
        };
        let response = format!(
          "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
          body.len()
        );
        stream.write_all(response.as_bytes()).await.ok();
      });
    }
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn connects_to_an_engine_older_than_the_client() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("docker.sock");
    let server = tokio::spawn(serve_older_engine(tokio::net::UnixListener::bind(&socket).unwrap()));

    let mut client = DockerClient::new(DockerRuntime::Custom {
      connection_string: socket.display().to_string(),
    });
    client.connect().await.unwrap();
    assert!(client.ping().await);
    assert_eq!(client.client().unwrap().client_version().minor_version, 54);
    server.abort();
  }
}
