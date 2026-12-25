use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Map, Value};

use super::{ColimaConfig, ColimaVm, ModelRunner, MountType, VmArch, VmOsInfo, VmRuntime, VmStatus, VmType};
use crate::files::{FileEntry, parse_listing, replace_file, shell_quote};
use crate::platform::colima_home;
use crate::process::{colima_cmd, stream_command, stream_until_dropped};

pub struct ColimaClient;

impl ColimaClient {
  pub fn new() -> Self {
    Self
  }

  /// Get colima version
  pub fn version() -> Result<String> {
    capture(colima_cmd().arg("version"))
  }

  /// Every machine, running or not, without what only its status tells. Asks
  /// nothing of the machines themselves, so it can be repeated freely.
  pub fn list_briefly() -> Result<Vec<ColimaVm>> {
    let listing = capture(colima_cmd().args(["list", "--json"]))?;
    listing
      .lines()
      .filter(|line| !line.trim().is_empty())
      .map(Self::parse_list_json)
      .collect()
  }

  /// Every machine, running or not.
  pub fn list() -> Result<Vec<ColimaVm>> {
    let mut machines = Self::list_briefly()?;
    for machine in &mut machines {
      if machine.status.is_running() {
        // Only this says which driver, mount type and sockets are in use, and
        // only the list knows the address.
        match Self::status(&machine.name) {
          Ok(status) => {
            let address = machine.address.take();
            *machine = ColimaVm { address, ..status };
          }
          Err(err) => tracing::warn!("status of {}: {err:#}", machine.name),
        }
      }
    }
    Ok(machines)
  }

  /// Run a Colima command on a machine, passing on what it says it is doing.
  pub async fn run(profile: &str, args: &[&str], mut on_progress: impl FnMut(String) + Send) -> Result<()> {
    let mut command = tokio::process::Command::from(profile_cmd(profile));
    let result = stream_command(command.args(args), |line| {
      // The rest comes from what Colima runs, and makes no sense by itself.
      if line.contains("msg=") {
        on_progress(log_message(&line));
      }
    });
    result.await.map_err(|err| match err.downcast_ref::<std::io::Error>() {
      Some(_) => missing(err),
      None => anyhow!(log_message(&err.to_string())),
    })
  }

  /// Run `script` as root inside a machine until it ends or this is dropped,
  /// passing on each line it prints.
  pub async fn follow(profile: &str, script: &str, on_line: impl FnMut(String) + Send) -> Result<()> {
    // Killing `colima` leaves the connection it opened, and with it the script.
    // So the script is stopped from the inside when its input ends.
    let guarded = format!(
      "exec 3<&0
({script}) 3<&- &
script=$!
{{ cat <&3; kill $script; }} >/dev/null 2>&1 &
wait $script"
    );
    let mut command = tokio::process::Command::from(profile_cmd(profile));
    command.args(["ssh", "--", "sudo", "sh", "-c", &guarded]);
    stream_until_dropped(&mut command, on_line).await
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
      Some("none") => VmRuntime::None,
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

  fn parse_status_json(json_str: &str, profile: &str) -> Result<ColimaVm> {
    let value: Value = serde_json::from_str(json_str)?;

    let runtime = match value["runtime"].as_str() {
      Some("containerd") => VmRuntime::Containerd,
      Some("incus") => VmRuntime::Incus,
      Some("none") => VmRuntime::None,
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
      name: profile.to_string(),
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
  fn status(profile: &str) -> Result<ColimaVm> {
    let status = capture(profile_cmd(profile).args(["status", "--json"]))?;
    Self::parse_status_json(&status, profile)
  }

  /// Write the settings of a machine that doesn't exist yet.
  pub fn write_new_config(profile: &str, config: &ColimaConfig) -> Result<()> {
    if Self::config_path(profile).exists() {
      return Err(anyhow!("there is already a machine named {profile}"));
    }
    Self::write_config(profile, config)
  }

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

  /// Run a shell command inside a machine and return what it prints.
  pub fn run_command(profile: &str, command: &str) -> Result<String> {
    capture(profile_cmd(profile).args(["ssh", "--", "sh", "-c", command]))
  }

  /// Get OS information from the VM
  pub fn get_os_info(name: &str) -> Result<VmOsInfo> {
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

  /// List files in a directory in the VM
  pub fn list_files(name: &str, path: &str) -> Result<Vec<FileEntry>> {
    // Without the slash, a link to a directory is listed as the link itself.
    let directory = shell_quote(&format!("{}/", path.trim_end_matches('/')));
    let output = Self::run_command(
      name,
      &format!("ls -la --time-style=long-iso {directory} 2>/dev/null || ls -la {directory}"),
    )?;
    Ok(parse_listing(&output, path))
  }

  /// Read a file from the VM
  pub fn read_file(name: &str, path: &str, max_lines: u32) -> Result<String> {
    Self::run_command(name, &format!("head -n {max_lines} {}", shell_quote(path)))
  }

  /// Resolve a symlink to its target path
  pub fn resolve_symlink(name: &str, path: &str) -> Result<String> {
    let output = Self::run_command(name, &format!("readlink -f {}", shell_quote(path)))?;
    Ok(output.trim().to_string())
  }

  /// Check if a path is a directory
  pub fn is_directory(name: &str, path: &str) -> Result<bool> {
    let output = Self::run_command(name, &format!("if test -d {}; then echo dir; fi", shell_quote(path)))?;
    Ok(output.contains("dir"))
  }

  /// Get running processes from the VM
  pub fn get_processes(name: &str) -> Result<String> {
    Self::run_command(name, "ps aux")
  }

  /// Get the config file path for a profile
  pub fn config_path(name: &str) -> PathBuf {
    colima_home().join(name).join("colima.yaml")
  }

  /// Read a profile's settings. Fails rather than guess when there are none
  /// or they make no sense, since what is read may be written back.
  pub fn read_config(name: &str) -> Result<ColimaConfig> {
    parse_config(&Self::read_config_text(name)?)
      .with_context(|| format!("reading {}", Self::config_path(name).display()))
  }

  /// A profile's settings as they are written.
  pub fn read_config_text(name: &str) -> Result<String> {
    let path = Self::config_path(name);
    std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))
  }

  /// Replace a profile's settings, if they make sense.
  pub fn write_config_text(name: &str, text: &str) -> Result<()> {
    parse_config(text)?;
    replace_file(&Self::config_path(name), text.as_bytes())
  }

  /// Change a profile's settings, keeping the ones [`ColimaConfig`] does not
  /// know.
  pub fn write_config(name: &str, config: &ColimaConfig) -> Result<()> {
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

  /// Delete downloads that no machine needs any more.
  pub fn prune() -> Result<String> {
    capture(colima_cmd().args(["prune", "--force"]))
  }

  /// The entry for `~/.ssh/config` that reaches a machine.
  pub fn ssh_config(profile: &str) -> Result<String> {
    capture(profile_cmd(profile).arg("ssh-config"))
  }

  /// Get the cache directory size
  pub fn cache_size() -> Result<String> {
    let cache_path = colima_home().join("_wrapper");

    if !cache_path.exists() {
      return Ok("0 B".to_string());
    }

    // Use du to get directory size
    let output = Command::new("du")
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
  pub fn run_provision_script(profile: &str, script: &str, as_root: bool) -> Result<String> {
    let run = format!("sh -c {}", shell_quote(script));
    Self::run_command(profile, &if as_root { format!("sudo {run}") } else { run })
  }

  /// Get the path to the default template file
  pub fn template_path() -> PathBuf {
    colima_home().join("_templates").join("default.yaml")
  }

  /// The settings new machines start from, as the user wrote them. Colima's
  /// own defaults when they wrote none.
  pub fn read_template() -> Result<String> {
    let path = Self::template_path();
    match std::fs::read_to_string(&path) {
      Ok(text) => Ok(text),
      Err(err) if err.kind() == std::io::ErrorKind::NotFound => crate::yaml::to_string(&ColimaConfig::default()),
      Err(err) => Err(err).with_context(|| format!("reading {}", path.display())),
    }
  }

  pub fn write_template(text: &str) -> Result<()> {
    parse_config(text)?;
    let path = Self::template_path();
    if let Some(folder) = path.parent() {
      std::fs::create_dir_all(folder)?;
    }
    replace_file(&path, text.as_bytes())
  }
}

impl Default for ColimaClient {
  fn default() -> Self {
    Self::new()
  }
}

fn profile_cmd(profile: &str) -> Command {
  let mut command = colima_cmd();
  // Colima enters the current folder inside the machine too, and gives up if
  // that one isn't shared with it.
  command.args(["--profile", profile]).current_dir("/");
  command
}

fn capture(command: &mut Command) -> Result<String> {
  let output = command.output().map_err(|err| missing(err.into()))?;
  if output.status.success() {
    return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
  }
  let errors = String::from_utf8_lossy(&output.stderr);
  match errors.lines().rev().find(|line| !line.trim().is_empty()) {
    Some(reason) => Err(anyhow!(log_message(reason))),
    None => Err(anyhow!("{}", output.status)),
  }
}

fn missing(err: anyhow::Error) -> anyhow::Error {
  match err.downcast_ref::<std::io::Error>() {
    Some(io) if io.kind() == std::io::ErrorKind::NotFound => anyhow!("Colima isn't installed"),
    _ => err,
  }
}

/// What a line of Colima's log says, without its time and level.
fn log_message(line: &str) -> String {
  let line = line.trim();
  let Some((_, message)) = line.split_once("msg=") else {
    return line.to_string();
  };
  // Go quotes messages with spaces the way JSON does, save for rare escapes.
  let quoted = serde_json::Deserializer::from_str(message).into_iter::<String>().next();
  match quoted {
    Some(Ok(message)) => message,
    _ => message.trim_matches('"').to_string(),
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
  fn log_lines_are_reduced_to_what_they_say() {
    let line = r#"time="2026-01-01T10:00:00Z" level=info msg="starting ..." context=vm"#;
    assert_eq!(log_message(line), "starting ...");
    let line = r#"time="2026-01-01T10:00:00Z" level=fatal msg="no \"disk\" left""#;
    assert_eq!(log_message(line), r#"no "disk" left"#);
    assert_eq!(log_message("level=info msg=done"), "done");
    assert_eq!(log_message(" plain text\n"), "plain text");
  }

  #[test]
  fn settings_that_cannot_be_read_are_not_replaced() {
    assert!(parse_config("cpu: many\n").is_err());
    assert!(merge_config(Some("cpu: [\n"), &ColimaConfig::default()).is_err());
    assert!(merge_config(Some("- cpu\n"), &ColimaConfig::default()).is_err());
  }
}
