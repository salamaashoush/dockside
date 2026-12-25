use std::path::PathBuf;
use std::process::Stdio;

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Map, Value};

use super::{ColimaConfig, ColimaVm, ModelRunner, MountType, VmArch, VmOsInfo, VmRuntime, VmStatus, VmType};
use crate::files::{FileEntry, parse_listing, replace_file, shell_quote};
use crate::platform::colima_home;
use crate::process::colima_cmd;

pub struct ColimaClient;

impl ColimaClient {
  pub fn new() -> Self {
    Self
  }

  /// Get colima version
  pub fn version() -> Result<String> {
    let output = colima_cmd()
      .arg("version")
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .output()?;

    if output.status.success() {
      let stdout = String::from_utf8_lossy(&output.stdout);
      Ok(stdout.trim().to_string())
    } else {
      Err(anyhow!("Failed to get colima version"))
    }
  }

  /// List all Colima VMs
  pub fn list() -> Result<Vec<ColimaVm>> {
    let cmd = colima_cmd();
    tracing::debug!("Running colima list with command: {:?}", cmd.get_program());

    let output = colima_cmd()
      .args(["list", "--json"])
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .output()?;

    let mut vms = Vec::new();

    if output.status.success() {
      let stdout = String::from_utf8_lossy(&output.stdout);
      tracing::debug!("colima list output: {}", stdout);
      for line in stdout.lines() {
        if line.trim().is_empty() {
          continue;
        }
        if let Ok(mut vm) = Self::parse_list_json(line) {
          // If VM is running, get detailed status
          if vm.status.is_running()
            && let Ok(detailed) = Self::status(Some(&vm.name))
          {
            vm = detailed;
            vm.status = VmStatus::Running;
          }
          vms.push(vm);
        }
      }
    } else {
      let stderr = String::from_utf8_lossy(&output.stderr);
      tracing::warn!("colima list failed with status {:?}: {}", output.status, stderr);
    }

    tracing::info!("Found {} Colima VMs", vms.len());

    // If no VMs found, check if default profile exists (might be stopped)
    if vms.is_empty()
      && let Ok(default_vm) = Self::status(None)
    {
      tracing::debug!("No VMs from list, found default profile via status");
      vms.push(default_vm);
    }

    Ok(vms)
  }

  fn parse_list_json(json_str: &str) -> Result<ColimaVm> {
    let value: Value = serde_json::from_str(json_str)?;

    let name = value["name"].as_str().unwrap_or("default").to_string();

    let status = match value["status"].as_str() {
      Some("Running") => VmStatus::Running,
      Some("Stopped") => VmStatus::Stopped,
      _ => VmStatus::Unknown,
    };

    let runtime = match value["runtime"].as_str() {
      Some("containerd") => VmRuntime::Containerd,
      Some("incus") => VmRuntime::Incus,
      _ => VmRuntime::Docker,
    };

    let arch = match value["arch"].as_str() {
      Some("x86_64") => VmArch::X86_64,
      _ => VmArch::Aarch64,
    };

    let cpus = u32::try_from(value["cpus"].as_u64().or_else(|| value["cpu"].as_u64()).unwrap_or(2)).unwrap_or(2);
    let memory = value["memory"].as_u64().unwrap_or(2 * 1024 * 1024 * 1024);
    let disk = value["disk"].as_u64().unwrap_or(60 * 1024 * 1024 * 1024);
    // Use kubernetes field directly - note: colima list may have stale data
    // For running VMs, we get accurate data from colima status
    let kubernetes = value["kubernetes"].as_bool().unwrap_or(false);
    let address = value["address"].as_str().map(ToString::to_string);

    Ok(ColimaVm {
      name,
      status,
      runtime,
      arch,
      cpus,
      memory,
      disk,
      kubernetes,
      address,
      ..Default::default()
    })
  }

  fn parse_status_json(json_str: &str, profile_name: Option<&str>) -> Result<ColimaVm> {
    let value: Value = serde_json::from_str(json_str)?;

    // Use the profile_name we were called with, falling back to parsing display_name
    let name = if let Some(p) = profile_name {
      p.to_string()
    } else {
      // Try to extract from display_name like "colima [profile=salama]" -> "salama"
      // or just use "default"
      value["display_name"]
        .as_str()
        .and_then(|s| {
          if s.contains("[profile=") {
            s.split("[profile=")
              .nth(1)
              .and_then(|p| p.strip_suffix(']'))
              .map(ToString::to_string)
          } else {
            None
          }
        })
        .or_else(|| value["name"].as_str().map(ToString::to_string))
        .unwrap_or_else(|| "default".to_string())
    };

    let runtime = match value["runtime"].as_str() {
      Some("containerd") => VmRuntime::Containerd,
      Some("incus") => VmRuntime::Incus,
      _ => VmRuntime::Docker,
    };

    let arch = match value["arch"].as_str() {
      Some("x86_64") => VmArch::X86_64,
      _ => VmArch::Aarch64,
    };

    let vm_type = match value["driver"].as_str() {
      Some(d) if d.contains("QEMU") => Some(VmType::Qemu),
      Some(d) if d.contains("Virtualization") => Some(VmType::Vz),
      Some(d) if d.to_lowercase().contains("krunkit") || d.to_lowercase().contains("libkrun") => Some(VmType::Krunkit),
      _ => None,
    };

    let mount_type = match value["mount_type"].as_str() {
      Some("sshfs") => Some(MountType::Sshfs),
      Some("9p") => Some(MountType::NineP),
      Some("virtiofs") => Some(MountType::Virtiofs),
      _ => None,
    };

    let cpus = u32::try_from(value["cpu"].as_u64().or_else(|| value["cpus"].as_u64()).unwrap_or(2)).unwrap_or(2);
    let memory = value["memory"].as_u64().unwrap_or(2 * 1024 * 1024 * 1024);
    let disk = value["disk"].as_u64().unwrap_or(60 * 1024 * 1024 * 1024);
    // Use kubernetes field directly from colima status --json (most reliable source)
    let kubernetes = value["kubernetes"].as_bool().unwrap_or(false);

    let docker_socket = value["docker_socket"].as_str().map(ToString::to_string);
    let containerd_socket = value["containerd_socket"].as_str().map(ToString::to_string);
    let driver = value["driver"].as_str().map(ToString::to_string);

    Ok(ColimaVm {
      name,
      status: VmStatus::Running, // status command only works on running VMs
      runtime,
      arch,
      cpus,
      memory,
      disk,
      kubernetes,
      address: None,
      driver,
      vm_type,
      mount_type,
      docker_socket,
      containerd_socket,
      hostname: None,
      rosetta: false,
      ssh_agent: false,
    })
  }

  /// Get detailed status of a VM (only works when running)
  pub fn status(name: Option<&str>) -> Result<ColimaVm> {
    let mut cmd = colima_cmd();
    cmd.arg("status").arg("--json");

    if let Some(n) = name
      && n != "default"
    {
      cmd.arg("--profile").arg(n);
    }

    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr);
      if stderr.contains("not running") || stderr.contains("does not exist") {
        return Ok(ColimaVm {
          name: name.unwrap_or("default").to_string(),
          status: VmStatus::Stopped,
          ..Default::default()
        });
      }
      return Err(anyhow!("colima status failed: {stderr}"));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Self::parse_status_json(&stdout, name)
  }

  /// Create a VM. Fails when the profile exists, whose settings and disk
  /// would otherwise be taken over.
  pub fn create(profile: &str, config: &ColimaConfig) -> Result<()> {
    if Self::config_path(Some(profile)).exists() {
      return Err(anyhow!("there is already a machine named {profile}"));
    }
    Self::start_with_config(profile, config)
  }

  /// Start a VM using config file approach
  /// This writes the config to the YAML file then starts colima
  pub fn start_with_config(profile: &str, config: &ColimaConfig) -> Result<()> {
    // Write config to the profile's config file
    let profile_opt = if profile == "default" { None } else { Some(profile) };
    Self::write_config(profile_opt, config)?;

    // Start with the profile (colima will read from config file)
    let mut cmd = colima_cmd();
    cmd.arg("start");

    if profile != "default" {
      cmd.arg("--profile").arg(profile);
    }

    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr);
      return Err(anyhow!("colima start failed: {stderr}"));
    }

    Ok(())
  }

  /// Start an existing VM (uses its existing config file)
  pub fn start_existing(name: Option<&str>) -> Result<()> {
    let mut cmd = colima_cmd();
    cmd.arg("start");

    if let Some(n) = name
      && n != "default"
    {
      cmd.arg("--profile").arg(n);
    }

    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr);
      return Err(anyhow!("colima start failed: {stderr}"));
    }

    Ok(())
  }

  /// Stop a VM
  pub fn stop(name: Option<&str>) -> Result<()> {
    let mut cmd = colima_cmd();
    cmd.arg("stop");

    if let Some(n) = name
      && n != "default"
    {
      cmd.arg("--profile").arg(n);
    }

    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr);
      return Err(anyhow!("colima stop failed: {stderr}"));
    }

    Ok(())
  }

  /// Restart a VM
  pub fn restart(name: Option<&str>) -> Result<()> {
    let mut cmd = colima_cmd();
    cmd.arg("restart");

    if let Some(n) = name
      && n != "default"
    {
      cmd.arg("--profile").arg(n);
    }

    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr);
      return Err(anyhow!("colima restart failed: {stderr}"));
    }

    Ok(())
  }

  /// Delete a VM
  pub fn delete(name: Option<&str>, force: bool) -> Result<()> {
    let mut cmd = colima_cmd();
    cmd.arg("delete");

    if let Some(n) = name
      && n != "default"
    {
      cmd.arg("--profile").arg(n);
    }

    if force {
      cmd.arg("--force");
    }

    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr);
      return Err(anyhow!("colima delete failed: {stderr}"));
    }

    Ok(())
  }

  /// Run a command in the VM via SSH
  /// Run `colima model <subcommand>` with the given runner.
  /// Captures stdout+stderr; returns combined output for display.
  fn model_cmd(profile: Option<&str>, runner: ModelRunner, sub_args: &[&str]) -> Result<String> {
    let mut cmd = colima_cmd();
    cmd.arg("model");
    if let Some(p) = profile
      && p != "default"
    {
      cmd.arg("--profile").arg(p);
    }
    cmd.arg("--runner").arg(runner.as_arg());
    for a in sub_args {
      cmd.arg(a);
    }
    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;
    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.is_empty() {
      if !combined.is_empty() {
        combined.push('\n');
      }
      combined.push_str(&stderr);
    }
    if !output.status.success() {
      return Err(anyhow!(combined));
    }
    Ok(combined)
  }

  /// `colima model setup` — install/update runner inside VM.
  pub fn model_setup(profile: Option<&str>, runner: ModelRunner) -> Result<String> {
    Self::model_cmd(profile, runner, &["setup"])
  }

  /// `colima model list` — pulled models. Returns raw text.
  pub fn model_list(profile: Option<&str>, runner: ModelRunner) -> Result<String> {
    Self::model_cmd(profile, runner, &["list"])
  }

  /// `colima model pull <name>` — download model.
  pub fn model_pull(profile: Option<&str>, runner: ModelRunner, name: &str) -> Result<String> {
    Self::model_cmd(profile, runner, &["pull", name])
  }

  /// Build the `colima model serve` command without running it. Caller
  /// can spawn it in a terminal session so the user sees streaming
  /// output and can stop it with Ctrl-C.
  #[must_use]
  pub fn model_serve_args(profile: Option<&str>, runner: ModelRunner, name: &str, port: u16) -> Vec<String> {
    let mut args: Vec<String> = vec!["model".into()];
    if let Some(p) = profile
      && p != "default"
    {
      args.push("--profile".into());
      args.push(p.into());
    }
    args.push("--runner".into());
    args.push(runner.as_arg().into());
    args.push("serve".into());
    args.push(name.into());
    args.push("--port".into());
    args.push(port.to_string());
    args
  }

  pub fn run_command(name: Option<&str>, command: &str) -> Result<String> {
    let mut cmd = colima_cmd();
    cmd.arg("ssh");

    if let Some(n) = name
      && n != "default"
    {
      cmd.arg("--profile").arg(n);
    }

    cmd.arg("--").arg("sh").arg("-c").arg(command);

    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if output.status.success() {
      Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
      let stderr = String::from_utf8_lossy(&output.stderr);
      Err(anyhow!("Command failed: {stderr}"))
    }
  }

  /// Get OS information from the VM
  pub fn get_os_info(name: Option<&str>) -> Result<VmOsInfo> {
    // Get OS release info
    let os_release = Self::run_command(name, "cat /etc/os-release 2>/dev/null || echo ''")?;

    // Get kernel info
    let kernel = Self::run_command(name, "uname -r 2>/dev/null || echo 'unknown'")?;

    // Get architecture
    let arch = Self::run_command(name, "uname -m 2>/dev/null || echo 'unknown'")?;

    let mut info = VmOsInfo {
      kernel: kernel.trim().to_string(),
      arch: arch.trim().to_string(),
      ..Default::default()
    };

    // Parse os-release
    for line in os_release.lines() {
      if let Some((key, value)) = line.split_once('=') {
        let value = value.trim_matches('"');
        match key {
          "PRETTY_NAME" => info.pretty_name = value.to_string(),
          "NAME" => info.name = value.to_string(),
          "VERSION" => info.version = value.to_string(),
          "VERSION_ID" => info.version_id = value.to_string(),
          "ID" => info.id = value.to_string(),
          _ => {}
        }
      }
    }

    Ok(info)
  }

  /// Get system logs from the VM
  pub fn get_system_logs(name: Option<&str>, lines: u32) -> Result<String> {
    Self::run_command(
      name,
      &format!("sudo journalctl --no-pager -n {lines} 2>/dev/null || echo 'Unable to fetch logs'"),
    )
  }

  /// Get Docker service logs from the VM
  pub fn get_docker_logs(name: Option<&str>, lines: u32) -> Result<String> {
    Self::run_command(
      name,
      &format!("sudo journalctl -u docker --no-pager -n {lines} 2>/dev/null || echo 'Unable to fetch Docker logs'"),
    )
  }

  /// Get containerd service logs from the VM
  pub fn get_containerd_logs(name: Option<&str>, lines: u32) -> Result<String> {
    Self::run_command(
      name,
      &format!(
        "sudo journalctl -u containerd --no-pager -n {lines} 2>/dev/null || echo 'Unable to fetch containerd logs'"
      ),
    )
  }

  /// List files in a directory in the VM
  pub fn list_files(name: Option<&str>, path: &str) -> Result<Vec<FileEntry>> {
    // Without the slash, a link to a directory is listed as the link itself.
    let directory = shell_quote(&format!("{}/", path.trim_end_matches('/')));
    let output = Self::run_command(
      name,
      &format!("ls -la --time-style=long-iso {directory} 2>/dev/null || ls -la {directory}"),
    )?;
    Ok(parse_listing(&output, path))
  }

  /// Read a file from the VM
  pub fn read_file(name: Option<&str>, path: &str, max_lines: u32) -> Result<String> {
    Self::run_command(name, &format!("head -n {max_lines} {}", shell_quote(path)))
  }

  /// Resolve a symlink to its target path
  pub fn resolve_symlink(name: Option<&str>, path: &str) -> Result<String> {
    let output = Self::run_command(name, &format!("readlink -f {}", shell_quote(path)))?;
    Ok(output.trim().to_string())
  }

  /// Check if a path is a directory
  pub fn is_directory(name: Option<&str>, path: &str) -> Result<bool> {
    let output = Self::run_command(name, &format!("if test -d {}; then echo dir; fi", shell_quote(path)))?;
    Ok(output.contains("dir"))
  }

  /// Get disk usage info from the VM
  pub fn get_disk_usage(name: Option<&str>) -> Result<String> {
    Self::run_command(name, "df -h / 2>/dev/null || echo 'Unable to get disk usage'")
  }

  /// Get memory info from the VM
  pub fn get_memory_info(name: Option<&str>) -> Result<String> {
    Self::run_command(name, "free -h 2>/dev/null || echo 'Unable to get memory info'")
  }

  /// Get running processes from the VM
  pub fn get_processes(name: Option<&str>) -> Result<String> {
    Self::run_command(
      name,
      "ps aux --sort=-%mem 2>/dev/null | head -20 || echo 'Unable to get processes'",
    )
  }

  /// Get the config file path for a profile
  pub fn config_path(name: Option<&str>) -> PathBuf {
    colima_home().join(name.unwrap_or("default")).join("colima.yaml")
  }

  /// Read a profile's settings. Fails rather than guess when there are none
  /// or they make no sense, since what is read may be written back.
  pub fn read_config(name: Option<&str>) -> Result<ColimaConfig> {
    let path = Self::config_path(name);
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    parse_config(&text).with_context(|| format!("reading {}", path.display()))
  }

  /// Change a profile's settings, keeping the ones [`ColimaConfig`] does not
  /// know.
  pub fn write_config(name: Option<&str>, config: &ColimaConfig) -> Result<()> {
    let path = Self::config_path(name);
    let existing = match std::fs::read_to_string(&path) {
      Ok(text) => Some(text),
      Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
      Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
    };
    let text = merge_config(existing.as_deref(), config).with_context(|| format!("updating {}", path.display()))?;
    if let Some(folder) = path.parent() {
      std::fs::create_dir_all(folder)?;
    }
    replace_file(&path, text.as_bytes())
  }

  /// Update the container runtime in the VM
  /// This updates Docker/containerd to the latest version
  pub fn update(name: Option<&str>) -> Result<()> {
    let mut cmd = colima_cmd();
    cmd.arg("update");

    if let Some(n) = name
      && n != "default"
    {
      cmd.arg("--profile").arg(n);
    }

    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr);
      return Err(anyhow!("colima update failed: {stderr}"));
    }

    Ok(())
  }

  /// Prune cached downloaded assets (VM images, etc.)
  pub fn prune(all: bool, force: bool) -> Result<String> {
    let mut cmd = colima_cmd();
    cmd.arg("prune");

    if all {
      cmd.arg("--all");
    }

    if force {
      cmd.arg("--force");
    }

    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr);
      return Err(anyhow!("colima prune failed: {stderr}"));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
  }

  /// Get the SSH configuration for a profile
  /// Returns the SSH config that can be added to ~/.ssh/config
  pub fn ssh_config(name: Option<&str>) -> Result<String> {
    let mut cmd = colima_cmd();
    cmd.arg("ssh-config");

    if let Some(n) = name
      && n != "default"
    {
      cmd.arg("--profile").arg(n);
    }

    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr);
      return Err(anyhow!("colima ssh-config failed: {stderr}"));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
  }

  /// Get the cache directory size
  pub fn cache_size() -> Result<String> {
    let cache_path = colima_home().join("_wrapper");

    if !cache_path.exists() {
      return Ok("0 B".to_string());
    }

    // Use du to get directory size
    let output = std::process::Command::new("du")
      .args(["-sh", &cache_path.to_string_lossy()])
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .output()?;

    if output.status.success() {
      let stdout = String::from_utf8_lossy(&output.stdout);
      // Format: "123M\t/path/to/dir"
      if let Some(size) = stdout.split_whitespace().next() {
        return Ok(size.to_string());
      }
    }

    Ok("Unknown".to_string())
  }

  /// Run a provision script in the VM
  pub fn run_provision_script(name: Option<&str>, script: &str, as_root: bool) -> Result<String> {
    let command = if as_root {
      format!("sudo sh -c '{}'", script.replace('\'', "'\"'\"'"))
    } else {
      format!("sh -c '{}'", script.replace('\'', "'\"'\"'"))
    };

    Self::run_command(name, &command)
  }

  /// Get the path to the default template file
  pub fn template_path() -> PathBuf {
    colima_home().join("_templates").join("default.yaml")
  }

  /// Read the default template content
  /// First tries to read from ~/.colima/_templates/default.yaml
  /// Falls back to `colima template --print` if file doesn't exist
  pub fn read_template() -> Result<String> {
    let path = Self::template_path();

    // Try reading from file first
    if path.exists()
      && let Ok(content) = std::fs::read_to_string(&path)
    {
      return Ok(content);
    }

    // Fall back to colima template --print
    let mut cmd = colima_cmd();
    cmd.args(["template", "--print"]);
    let output = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output()?;

    if output.status.success() {
      Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
      Err(anyhow!("Failed to read template"))
    }
  }

  /// Write the default template content
  pub fn write_template(content: &str) -> Result<()> {
    let path = Self::template_path();
    if let Some(parent) = path.parent() {
      std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, content).map_err(|e| anyhow!("Failed to write template: {e}"))
  }
}

impl Default for ColimaClient {
  fn default() -> Self {
    Self::new()
  }
}

/// Settings that hold further settings, rather than something the user listed.
const GROUPS: [&str; 2] = ["kubernetes", "network"];

fn parse_config(text: &str) -> Result<ColimaConfig> {
  let mut settings: Map<String, Value> = crate::yaml::from_str(text)?;
  // Colima takes both of these to mean that a setting was left out.
  let is_set = |value: &Value| !value.is_null() && value != "";
  settings.retain(|_, value| is_set(value));
  for group in GROUPS {
    if let Some(Value::Object(group)) = settings.get_mut(group) {
      group.retain(|_, value| is_set(value));
    }
  }
  Ok(serde_json::from_value(settings.into())?)
}

/// `existing` with the settings that differ from it in `config`. The others
/// stay as they are written, since a default may mean something else to Colima
/// than to us.
fn merge_config(existing: Option<&str>, config: &ColimaConfig) -> Result<String> {
  let Some(existing) = existing.filter(|text| !text.trim().is_empty()) else {
    return crate::yaml::to_string(config);
  };
  let mut settings: Map<String, Value> = crate::yaml::from_str(existing)?;
  let before = serde_json::to_value(parse_config(existing)?)?;
  let after = serde_json::to_value(config)?;
  apply_changes(&mut settings, &before, &after);
  crate::yaml::to_string(&settings)
}

fn apply_changes(settings: &mut Map<String, Value>, before: &Value, after: &Value) {
  for (key, value) in after.as_object().into_iter().flatten() {
    if before[key] == *value {
      continue;
    }
    match settings.get_mut(key) {
      Some(Value::Object(group)) if GROUPS.contains(&key.as_str()) => apply_changes(group, &before[key], value),
      _ => {
        settings.insert(key.clone(), value.clone());
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::colima::MountConfig;

  const CONFIG: &str = "\
cpu: 4
arch: ''
memory: 4.5
runtime: docker
modelRunner: docker
kubernetes:
  enabled: false
  k3sArgs:
    - --disable=traefik
network:
  dns: null
  gatewayAddress: 192.168.5.2
docker:
  data-root: /data
mounts:
  - location: /srv
    writable: true
env:
  KEEP: 'yes'
  DROP: 'no'
";

  #[test]
  fn changing_one_setting_keeps_the_others() {
    let mut config = parse_config(CONFIG).unwrap();
    assert!((config.memory - 4.5).abs() < f64::EPSILON);
    assert_eq!(config.network.dns, Vec::<String>::new());
    config.kubernetes.enabled = true;
    config.env.remove("DROP");
    config.env.insert("EMPTY".into(), String::new());

    let text = merge_config(Some(CONFIG), &config).unwrap();
    let value: Value = crate::yaml::from_str(&text).unwrap();
    assert_eq!((&value["arch"], &value["vmType"]), (&"".into(), &Value::Null));
    assert_eq!(value["modelRunner"], "docker");
    assert_eq!(value["network"]["gatewayAddress"], "192.168.5.2");
    assert_eq!(value["kubernetes"]["enabled"], true);
    assert_eq!(value["env"], serde_json::json!({ "KEEP": "yes", "EMPTY": "" }));
    let config = parse_config(&text).unwrap();
    assert_eq!(config.cpu, 4);
    assert_eq!(config.mounts, [MountConfig::new("/srv", true)]);
    assert_eq!(config.docker["data-root"], "/data");
    assert_eq!(config.env["EMPTY"], "");
  }

  #[test]
  fn settings_that_cannot_be_read_are_not_replaced() {
    assert!(parse_config("cpu: many\n").is_err());
    assert!(merge_config(Some("cpu: [\n"), &ColimaConfig::default()).is_err());
    assert!(merge_config(Some("- cpu\n"), &ColimaConfig::default()).is_err());
  }
}
