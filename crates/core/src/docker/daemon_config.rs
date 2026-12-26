//! The configuration file of a Docker engine that runs on this computer.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value};

use crate::files::replace_file;
use crate::process::find_binary;

/// What the file says. Everything in it that Dockside knows nothing about
/// stays as it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DaemonConfig {
  root: Map<String, Value>,
}

impl DaemonConfig {
  /// Fails when this isn't a configuration, so that nobody mistakes a broken
  /// one for an empty one.
  pub fn parse(text: &str) -> Result<Self> {
    if text.trim().is_empty() {
      return Ok(Self::default());
    }
    match serde_json::from_str(text)? {
      Value::Object(root) => Ok(Self { root }),
      _ => bail!("it has to be a JSON object, in braces"),
    }
  }

  pub fn to_text(&self) -> String {
    serde_json::to_string_pretty(&self.root).unwrap_or_default() + "\n"
  }

  /// The value at `path`, whose parts are separated by slashes.
  pub fn get(&self, path: &str) -> Option<&Value> {
    let mut parts = path.split('/');
    let first = self.root.get(parts.next()?)?;
    parts.try_fold(first, |value, part| value.get(part))
  }

  /// Set the value at `path`, or take it out. Objects left empty go too.
  pub fn set(&mut self, path: &str, value: Option<Value>) {
    set(&mut self.root, path, value);
  }
}

fn set(object: &mut Map<String, Value>, path: &str, value: Option<Value>) {
  let Some((name, rest)) = path.split_once('/') else {
    match value {
      Some(value) => object.insert(path.to_string(), value),
      None => object.remove(path),
    };
    return;
  };
  if value.is_none() && !object.contains_key(name) {
    return;
  }
  let inner = object.entry(name).or_insert_with(|| Value::Object(Map::new()));
  if !inner.is_object() {
    *inner = Value::Object(Map::new());
  }
  if let Value::Object(inner) = inner {
    set(inner, rest, value);
    if inner.is_empty() {
      object.remove(name);
    }
  }
}

/// Where an engine keeps its configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonConfigFile {
  /// The whole computer's. Only an administrator can change it.
  System(PathBuf),
  /// That of an engine the user runs without being one.
  Rootless(PathBuf),
}

impl DaemonConfigFile {
  /// That of the engine behind `socket`.
  pub fn of(socket: &str) -> Self {
    if socket.contains("/run/user/") {
      let folder = dirs::config_dir().unwrap_or_default();
      Self::Rootless(folder.join("docker/daemon.json"))
    } else {
      Self::System("/etc/docker/daemon.json".into())
    }
  }

  pub fn path(&self) -> &Path {
    match self {
      Self::System(path) | Self::Rootless(path) => path,
    }
  }

  /// The text of the file. Empty when there is none yet.
  pub fn read(&self) -> Result<String> {
    match std::fs::read_to_string(self.path()) {
      Ok(text) => Ok(text),
      Err(err) if err.kind() == ErrorKind::NotFound => Ok(String::new()),
      Err(err) => Err(anyhow!(err).context(format!("reading {}", self.path().display()))),
    }
  }

  /// Replace the file, after the engine itself has agreed to it. The previous
  /// one is kept beside it.
  pub fn write(&self, config: &DaemonConfig) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let draft = folder.path().join("daemon.json");
    std::fs::write(&draft, config.to_text())?;
    check(&draft)?;
    match self {
      Self::Rootless(path) => {
        if let Some(parent) = path.parent() {
          std::fs::create_dir_all(parent)?;
        }
        if path.exists() {
          std::fs::copy(path, path.with_extension("json.bak"))?;
        }
        replace_file(path, config.to_text().as_bytes())
      }
      Self::System(path) => {
        // In one step, so that a failure can't leave half a file. A window
        // asks for the password.
        let script = r#"set -e
mkdir -p "$(dirname "$2")"
if [ -e "$2" ]; then cp -p "$2" "$2.bak"; fi
install -m 644 "$1" "$2.new"
mv -f "$2.new" "$2""#;
        let mut write = Command::new("pkexec");
        write.args(["sh", "-c", script, "sh"]).arg(&draft).arg(path);
        run(&mut write).with_context(|| format!("writing {}", path.display()))
      }
    }
  }
}

/// Ask the engine's own program whether it would accept the file. Older ones
/// can't tell.
fn check(file: &Path) -> Result<()> {
  let Some(dockerd) = find_binary("dockerd") else {
    return Ok(());
  };
  let output = Command::new(dockerd)
    .arg("--validate")
    .arg("--config-file")
    .arg(file)
    .output()?;
  let said = String::from_utf8_lossy(&output.stderr);
  if output.status.success() || said.contains("unknown flag") {
    return Ok(());
  }
  bail!("Docker doesn't accept it: {}", said.trim())
}

fn run(command: &mut Command) -> Result<()> {
  let output = command.output()?;
  if output.status.success() {
    return Ok(());
  }
  let said = String::from_utf8_lossy(&output.stderr);
  match said.trim() {
    "" => bail!("permission was not given"),
    said => bail!("{said}"),
  }
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  #[test]
  fn what_is_unknown_stays() {
    let text = r#"{ "hosts": ["fd://"], "proxies": { "ftp-proxy": "x" }, "zeta": 1, "alpha": 2 }"#;
    let mut config = DaemonConfig::parse(text).unwrap();
    config.set("debug", Some(json!(true)));
    config.set("proxies/http-proxy", Some(json!("http://proxy.example.com")));
    let saved = DaemonConfig::parse(&config.to_text()).unwrap();
    assert_eq!(saved.get("hosts"), Some(&json!(["fd://"])));
    assert_eq!(saved.get("proxies/ftp-proxy"), Some(&json!("x")));
    assert_eq!(
      saved.get("proxies/http-proxy"),
      Some(&json!("http://proxy.example.com"))
    );
    assert_eq!(saved.get("zeta"), Some(&json!(1)));
  }

  #[test]
  fn taking_out_the_last_value_takes_out_its_object() {
    let mut config = DaemonConfig::default();
    config.set("log-opts/max-size", Some(json!("10m")));
    config.set("log-opts/max-size", None);
    config.set("proxies/no-proxy", None);
    assert_eq!(config, DaemonConfig::default());
  }

  #[test]
  fn a_broken_file_is_not_an_empty_one() {
    assert!(DaemonConfig::parse("{ \"debug\": true").is_err());
    assert!(DaemonConfig::parse("[]").is_err());
    assert_eq!(DaemonConfig::parse(" \n").unwrap(), DaemonConfig::default());
  }

  #[test]
  fn saving_keeps_the_previous_file() {
    let folder = tempfile::tempdir().unwrap();
    let file = DaemonConfigFile::Rootless(folder.path().join("docker/daemon.json"));
    assert_eq!(file.read().unwrap(), "");
    let mut config = DaemonConfig::default();
    file.write(&config).unwrap();
    config.set("debug", Some(json!(true)));
    file.write(&config).unwrap();
    assert_eq!(DaemonConfig::parse(&file.read().unwrap()).unwrap(), config);
    assert!(folder.path().join("docker/daemon.json.bak").exists());
  }
}
