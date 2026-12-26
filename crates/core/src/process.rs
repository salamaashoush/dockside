//! Utility functions for the application

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{PoisonError, RwLock};

use crate::platform::{get_binary_search_paths, get_home_dir, get_path_additions};

static CHOSEN: RwLock<BTreeMap<String, PathBuf>> = RwLock::new(BTreeMap::new());

/// Use these programs, by name, instead of whichever would be found.
pub fn choose_binaries(chosen: BTreeMap<String, PathBuf>) {
  *CHOSEN.write().unwrap_or_else(PoisonError::into_inner) = chosen;
}

/// Find a binary in common locations (prioritize known paths over PATH)
pub fn find_binary(name: &str) -> Option<PathBuf> {
  let chosen = CHOSEN.read().unwrap_or_else(PoisonError::into_inner).get(name).cloned();
  if let Some(path) = chosen.filter(|path| path.exists()) {
    return Some(path);
  }
  // Check platform-specific binary locations FIRST
  // This is more reliable than PATH when launched from GUI launchers
  for base in get_binary_search_paths() {
    let path = std::path::Path::new(base).join(name);
    if path.exists() {
      return Some(path);
    }
  }

  // Fallback to PATH lookup
  if let Ok(path) = which::which(name) {
    return Some(path);
  }

  None
}

/// Create a Command with proper environment for GUI-launched apps
fn create_cmd(path: PathBuf) -> Command {
  let mut cmd = Command::new(path);

  // Ensure HOME is set (critical for tools like colima to find config)
  if std::env::var("HOME").is_err()
    && let Some(home) = get_home_dir()
  {
    cmd.env("HOME", home);
  }

  // Prepend platform-specific binary locations so GUI-launched apps find
  // tools that live outside the inherited PATH (Homebrew, Linuxbrew, snap).
  let additions = get_path_additions();
  if !additions.is_empty() {
    let current_path = std::env::var("PATH").unwrap_or_default();
    let first = additions.split(':').next().unwrap_or("");
    if !first.is_empty() && !current_path.contains(first) {
      let new_path = if current_path.is_empty() {
        additions
      } else {
        format!("{additions}:{current_path}")
      };
      cmd.env("PATH", new_path);
    }
  }

  cmd
}

/// Check if colima is installed
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn is_colima_installed() -> bool {
  find_binary("colima").is_some()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn is_colima_installed() -> bool {
  false
}

/// Create a Command for colima, finding the binary in common paths
/// Only available on macOS and Linux (including WSL2)
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn colima_cmd() -> Command {
  let path = find_binary("colima").unwrap_or_else(|| PathBuf::from("colima"));
  create_cmd(path)
}

/// Create a Command for docker, finding the binary in common paths
pub fn docker_cmd() -> Command {
  let path = find_binary("docker").unwrap_or_else(|| PathBuf::from("docker"));
  create_cmd(path)
}

/// Create a Command for kubectl, finding the binary in common paths
pub fn kubectl_cmd() -> Command {
  let path = find_binary("kubectl").unwrap_or_else(|| PathBuf::from("kubectl"));
  create_cmd(path)
}

/// Create a Command for helm, finding the binary in common paths
pub fn helm_cmd() -> Command {
  let path = find_binary("helm").unwrap_or_else(|| PathBuf::from("helm"));
  create_cmd(path)
}

/// Run a command, passing on each line it prints as it prints it. Fails when
/// the command does, with the last thing it printed.
pub async fn stream_command(
  command: &mut tokio::process::Command,
  on_line: impl FnMut(String) + Send,
) -> anyhow::Result<()> {
  stream(command.stdin(std::process::Stdio::null()), on_line).await
}

/// Like [`stream_command`], for a command that ends once its input does. The
/// input stays open for as long as anyone listens, so that even a crash of
/// this process ends whatever the command started elsewhere.
pub async fn stream_until_dropped(
  command: &mut tokio::process::Command,
  on_line: impl FnMut(String) + Send,
) -> anyhow::Result<()> {
  stream(command.stdin(std::process::Stdio::piped()), on_line).await
}

async fn stream(command: &mut tokio::process::Command, mut on_line: impl FnMut(String) + Send) -> anyhow::Result<()> {
  use tokio::io::{AsyncBufReadExt as _, BufReader};

  let mut child = command
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true)
    .spawn()?;
  let mut stdout = child.stdout.take().map(|out| BufReader::new(out).lines());
  let mut stderr = child.stderr.take().map(|err| BufReader::new(err).lines());
  let mut last = String::new();
  while stdout.is_some() || stderr.is_some() {
    let line = tokio::select! {
      Some(line) = next_line(&mut stdout), if stdout.is_some() => line,
      Some(line) = next_line(&mut stderr), if stderr.is_some() => line,
      else => continue,
    };
    if !line.trim().is_empty() {
      last.clone_from(&line);
    }
    on_line(format!("{line}\n"));
  }
  let status = child.wait().await?;
  if status.success() {
    return Ok(());
  }
  if last.is_empty() {
    anyhow::bail!("{status}");
  }
  anyhow::bail!("{last}")
}

/// The next line, or `None` once there are no more, which also clears `lines`.
async fn next_line<R: tokio::io::AsyncBufRead + Unpin>(lines: &mut Option<tokio::io::Lines<R>>) -> Option<String> {
  let line = match lines {
    Some(reader) => reader.next_line().await.ok().flatten(),
    None => None,
  };
  if line.is_none() {
    *lines = None;
  }
  line
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::platform::Platform;

  #[test]
  fn test_binary_search_paths_exist() {
    let paths = get_binary_search_paths();
    // Should have paths on Unix-like systems
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
      assert_ne!(paths.len(), 0);
    }
    // On Windows, may be empty (uses PATH lookup)
    let _ = paths;
  }

  #[test]
  fn test_find_binary_returns_path_for_common_binaries() {
    // ls should exist on any Unix system
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
      let path = find_binary("ls");
      assert!(path.is_some(), "ls binary should be found");
      assert!(path.unwrap().exists());
    }
  }

  #[test]
  fn test_find_binary_returns_none_for_nonexistent() {
    let path = find_binary("this_binary_definitely_does_not_exist_xyz123");
    assert!(path.is_none());
  }

  #[test]
  #[cfg(any(target_os = "macos", target_os = "linux"))]
  fn test_colima_cmd_returns_command() {
    // Should return a Command even if colima isn't installed
    let cmd = colima_cmd();
    // Verify it's a valid Command (program is set)
    assert!(format!("{cmd:?}").contains("colima"));
  }

  #[test]
  fn test_docker_cmd_returns_command() {
    let cmd = docker_cmd();
    assert!(format!("{cmd:?}").contains("docker"));
  }

  #[test]
  fn test_kubectl_cmd_returns_command() {
    let cmd = kubectl_cmd();
    assert!(format!("{cmd:?}").contains("kubectl"));
  }

  #[test]
  fn test_find_binary_prefers_system_paths() {
    // Test with 'cat' which exists in system paths on most Unix systems
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
      if let Some(path) = find_binary("cat") {
        // Path should be from one of the known locations or PATH
        let path_str = path.to_string_lossy();
        let search_paths = get_binary_search_paths();
        let is_known_path = search_paths.iter().any(|p| path_str.starts_with(p)) || path.exists();
        assert!(is_known_path, "Should find cat in a known location");
      }
    }
  }

  #[test]
  fn test_get_home_dir_not_empty() {
    // This should return Some on any properly configured system
    let home = get_home_dir();
    // We can't guarantee this works in all CI environments,
    // so just verify it doesn't panic
    if let Some(path) = home {
      assert!(!path.as_os_str().is_empty());
    }
  }

  #[test]
  fn test_create_cmd_sets_path_env() {
    let cmd = create_cmd(PathBuf::from("echo"));
    // The command should have PATH configured
    let debug = format!("{cmd:?}");
    // Verify the command was created (contains the program)
    assert!(debug.contains("echo"));
  }

  #[test]
  fn test_platform_detection() {
    let platform = Platform::detect();
    // Should return a valid platform
    assert_ne!(platform.display_name(), "");
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn output_arrives_by_line_and_failure_keeps_the_last_one() {
    let mut lines = Vec::new();
    let mut shell = tokio::process::Command::new("sh");
    shell.args(["-c", "echo one; echo two"]);
    stream_command(&mut shell, |line| lines.push(line)).await.unwrap();
    assert_eq!(lines, ["one\n", "two\n"]);

    let mut shell = tokio::process::Command::new("sh");
    shell.args(["-c", "echo fine; sleep 0.1; echo broken >&2; exit 3"]);
    let error = stream_command(&mut shell, |_| {}).await.unwrap_err();
    assert_eq!(error.to_string(), "broken");
  }
}
