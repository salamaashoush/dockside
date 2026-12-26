//! The logins `docker login` keeps on this computer. The engine doesn't have
//! them, so every request that needs one has to bring it.

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use bollard::auth::DockerCredentials;
use serde::Deserialize;

use crate::process::find_binary;

/// What Docker Hub is called in the file.
const HUB: &str = "https://index.docker.io/v1/";

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ConfigFile {
  auths: HashMap<String, Login>,
  /// The helper that keeps all logins.
  creds_store: Option<String>,
  /// Helpers of single registries, which come first.
  cred_helpers: HashMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Login {
  /// User and password, joined by a colon.
  auth: Option<String>,
  identitytoken: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct HelperAnswer {
  username: String,
  secret: String,
}

fn config_file() -> Option<PathBuf> {
  let folder = std::env::var_os("DOCKER_CONFIG").map(PathBuf::from);
  Some(
    folder
      .or_else(|| Some(dirs::home_dir()?.join(".docker")))?
      .join("config.json"),
  )
}

/// The registry `image` is in, as the file calls it.
fn registry_of(image: &str) -> &str {
  match image.split_once('/') {
    Some((host, _)) if host.contains(['.', ':']) || host == "localhost" => host,
    _ => HUB,
  }
}

/// `https://ghcr.io/v2/` and `ghcr.io` are the same registry.
fn host_of(registry: &str) -> &str {
  let address = registry.split_once("://").map_or(registry, |(_, address)| address);
  address.split('/').next().unwrap_or(address)
}

fn credentials(registry: &str, username: String, secret: String) -> DockerCredentials {
  let login = DockerCredentials {
    serveraddress: Some(registry.to_string()),
    ..DockerCredentials::default()
  };
  // What helpers answer when they hold a token instead of a password.
  if username == "<token>" {
    return DockerCredentials {
      identitytoken: Some(secret),
      ..login
    };
  }
  DockerCredentials {
    username: Some(username),
    password: Some(secret),
    ..login
  }
}

fn ask_helper(helper: &str, registry: &str) -> Option<DockerCredentials> {
  let program = find_binary(&format!("docker-credential-{helper}"))?;
  let mut child = Command::new(program)
    .arg("get")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .ok()?;
  child.stdin.take()?.write_all(registry.as_bytes()).ok()?;
  let output = child.wait_with_output().ok()?;
  // One without a login fails too.
  let answer: HelperAnswer = serde_json::from_slice(&output.stdout).ok()?;
  output
    .status
    .success()
    .then(|| credentials(registry, answer.username, answer.secret))
}

impl ConfigFile {
  fn read() -> Self {
    let text = config_file().and_then(|path| std::fs::read_to_string(path).ok());
    let Some(text) = text else {
      return Self::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|err| {
      tracing::warn!("docker's logins can't be read: {err}");
      Self::default()
    })
  }

  fn login(&self, registry: &str) -> Option<DockerCredentials> {
    let is_same = |other: &&String| host_of(other) == host_of(registry);
    let own_helper = self.cred_helpers.iter().find(|(other, _)| is_same(other));
    if let Some(helper) = own_helper.map(|(_, helper)| helper).or(self.creds_store.as_ref()) {
      return ask_helper(helper, registry);
    }
    let (_, login) = self.auths.iter().find(|(other, _)| is_same(other))?;
    if let Some(token) = login.identitytoken.clone().filter(|token| !token.is_empty()) {
      return Some(credentials(registry, "<token>".into(), token));
    }
    let auth = BASE64_STANDARD.decode(login.auth.as_ref()?).ok()?;
    let auth = String::from_utf8(auth).ok()?;
    let (username, password) = auth.split_once(':')?;
    Some(credentials(registry, username.into(), password.into()))
  }

  fn registries(&self) -> BTreeSet<&String> {
    self.auths.keys().chain(self.cred_helpers.keys()).collect()
  }
}

/// The login for the registry `image` is in, if there is one.
pub(super) async fn login_for(image: &str) -> Option<DockerCredentials> {
  let registry = registry_of(image).to_string();
  tokio::task::spawn_blocking(move || ConfigFile::read().login(&registry))
    .await
    .ok()?
}

/// Every login, by registry. A build may need several.
pub(super) async fn all_logins() -> HashMap<String, DockerCredentials> {
  let read = || {
    let config = ConfigFile::read();
    let registries = config.registries();
    let logins = registries.into_iter();
    logins
      .filter_map(|registry| Some((registry.clone(), config.login(registry)?)))
      .collect()
  };
  tokio::task::spawn_blocking(read).await.unwrap_or_default()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn images_belong_to_a_registry() {
    assert_eq!(registry_of("nginx"), HUB);
    assert_eq!(registry_of("acme/web:1"), HUB);
    assert_eq!(registry_of("ghcr.io/acme/web"), "ghcr.io");
    assert_eq!(registry_of("localhost/web"), "localhost");
    assert_eq!(registry_of("localhost:5000/web"), "localhost:5000");
  }

  #[test]
  fn logins_are_found_however_the_registry_is_written() {
    let auth = BASE64_STANDARD.encode("me:to:ken");
    let config: ConfigFile = serde_json::from_value(serde_json::json!({
      "auths": {
        "https://registry.example.com/v2/": { "auth": auth },
        "tokens.example.com": { "identitytoken": "abc" },
        "helped.example.com": {},
      },
      "currentContext": "default",
    }))
    .unwrap();
    let login = config.login("registry.example.com").unwrap();
    assert_eq!(login.username.as_deref(), Some("me"));
    assert_eq!(login.password.as_deref(), Some("to:ken"));
    let login = config.login("tokens.example.com").unwrap();
    assert_eq!(login.identitytoken.as_deref(), Some("abc"));
    assert_eq!(login.username, None);
    assert!(config.login("helped.example.com").is_none());
    assert!(config.login("example.com").is_none());
  }
}
