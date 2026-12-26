//! What Helm installed in a cluster. Helm keeps every revision of a release
//! in a secret, so reading them needs no Helm.

use std::collections::BTreeMap;
use std::io::Read;

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use futures::{StreamExt, TryStreamExt};
use jiff::Timestamp;
use k8s_openapi::api::core::v1::Secret;
use kube::api::{Api, ListParams};
use kube::core::{ObjectMeta, PartialObjectMeta};
use serde::Deserialize;
use serde_json::Value;

use super::{Age, ClusterSession, KubeClient};
use crate::process::helm_cmd;

const OWNED_BY_HELM: &str = "owner=helm";
/// A release takes up to a megabyte, so few at a time.
const AT_ONCE: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelmRevision {
  pub number: u32,
  /// Such as `deployed` or `superseded`.
  pub status: String,
  pub created: Option<Timestamp>,
}

/// Something a release put into the cluster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelmObject {
  pub kind: String,
  pub name: String,
  /// The release's, unless the chart says otherwise.
  pub namespace: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HelmRelease {
  pub name: String,
  pub namespace: String,
  pub chart: String,
  pub chart_version: String,
  pub app_version: String,
  /// Of what the chart is.
  pub description: String,
  /// What happened last, such as `Upgrade complete`, or why it failed.
  pub outcome: String,
  pub updated: Age,
  /// What the chart says to do next.
  pub notes: String,
  pub objects: Vec<HelmObject>,
  /// Oldest first. There is at least one.
  pub history: Vec<HelmRevision>,
}

impl HelmRelease {
  pub fn status(&self) -> &str {
    self.history.last().map_or("", |revision| &revision.status)
  }

  pub fn revision(&self) -> u32 {
    self.history.last().map_or(0, |revision| revision.number)
  }

  /// The newest one before this that worked.
  pub fn previous(&self) -> Option<u32> {
    let mut earlier = self.history.iter().rev().skip(1);
    let worked = earlier.find(|revision| revision.status == "superseded");
    worked.map(|revision| revision.number)
  }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Stored {
  info: StoredInfo,
  chart: StoredChart,
  /// What was set for this release.
  config: Value,
  manifest: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct StoredInfo {
  last_deployed: String,
  description: String,
  notes: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct StoredChart {
  metadata: StoredMetadata,
  /// What applies where nothing is set.
  values: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct StoredMetadata {
  name: String,
  version: String,
  app_version: String,
  description: String,
}

/// Helm compresses a release and encodes it once more than secrets are.
fn decode(data: &[u8]) -> Result<Stored> {
  let bytes = BASE64_STANDARD.decode(data)?;
  if !bytes.starts_with(&[0x1f, 0x8b]) {
    return Ok(serde_json::from_slice(&bytes)?);
  }
  let mut text = Vec::new();
  flate2::read::GzDecoder::new(bytes.as_slice()).read_to_end(&mut text)?;
  Ok(serde_json::from_slice(&text)?)
}

fn objects_of(manifest: &str, namespace: &str) -> Vec<HelmObject> {
  #[derive(Deserialize)]
  struct Object {
    kind: String,
    metadata: Metadata,
  }
  #[derive(Deserialize)]
  struct Metadata {
    name: String,
    namespace: Option<String>,
  }
  let mut documents = vec![String::new()];
  for line in manifest.lines() {
    if line.trim_end() == "---" {
      documents.push(String::new());
    } else if let Some(document) = documents.last_mut() {
      document.push_str(line);
      document.push('\n');
    }
  }
  let objects = documents
    .iter()
    .filter_map(|document| crate::yaml::from_str::<Object>(document).ok());
  objects
    .map(|object| HelmObject {
      kind: object.kind,
      name: object.metadata.name,
      namespace: object.metadata.namespace.unwrap_or_else(|| namespace.to_string()),
    })
    .collect()
}

fn revision_of(secret: &ObjectMeta) -> Option<(String, HelmRevision)> {
  let labels = secret.labels.as_ref()?;
  let created = secret.creation_timestamp.as_ref();
  let revision = HelmRevision {
    number: labels.get("version")?.parse().ok()?,
    status: labels.get("status").cloned().unwrap_or_default(),
    created: created.and_then(|time| crate::time::from_unix(time.0.as_second())),
  };
  Some((labels.get("name")?.clone(), revision))
}

/// The revisions of each release, by namespace and name.
fn group(secrets: Vec<PartialObjectMeta<Secret>>) -> BTreeMap<(String, String), Vec<HelmRevision>> {
  let mut releases: BTreeMap<_, Vec<HelmRevision>> = BTreeMap::new();
  for secret in secrets {
    if let Some((name, revision)) = revision_of(&secret.metadata) {
      let namespace = secret.metadata.namespace.unwrap_or_default();
      releases.entry((namespace, name)).or_default().push(revision);
    }
  }
  for revisions in releases.values_mut() {
    revisions.sort_by_key(|revision| revision.number);
  }
  releases
}

impl KubeClient {
  async fn stored_release(&self, namespace: &str, name: &str, revision: u32) -> Result<Stored> {
    let secrets: Api<Secret> = Api::namespaced(self.client.clone(), namespace);
    let secret = secrets.get(&format!("sh.helm.release.v1.{name}.v{revision}")).await?;
    let data = secret.data.unwrap_or_default().remove("release");
    decode(&data.context("the secret has no release in it")?.0)
  }

  pub async fn list_releases(&self, namespace: Option<&str>) -> Result<Vec<HelmRelease>> {
    let secrets: Api<Secret> = match namespace {
      Some(namespace) => Api::namespaced(self.client.clone(), namespace),
      None => Api::all(self.client.clone()),
    };
    let listed = secrets
      .list_metadata(&ListParams::default().labels(OWNED_BY_HELM))
      .await?;
    let releases = group(listed.items)
      .into_iter()
      .map(|((namespace, name), history)| async move {
        let latest = history.last().map_or(0, |revision| revision.number);
        let stored = match self.stored_release(&namespace, &name, latest).await {
          Ok(stored) => stored,
          // It may be gone already, and one broken release shouldn't hide others.
          Err(err) => Stored {
            info: StoredInfo {
              description: format!("Couldn't be read: {err:#}"),
              ..Default::default()
            },
            ..Default::default()
          },
        };
        anyhow::Ok(HelmRelease {
          objects: objects_of(&stored.manifest, &namespace),
          chart: stored.chart.metadata.name,
          chart_version: stored.chart.metadata.version,
          app_version: stored.chart.metadata.app_version,
          description: stored.chart.metadata.description,
          outcome: stored.info.description,
          updated: Age::since(stored.info.last_deployed.parse().ok()),
          notes: stored.info.notes,
          name,
          namespace,
          history,
        })
      });
    futures::stream::iter(releases).buffered(AT_ONCE).try_collect().await
  }

  /// What was set for a release, and what the chart has where nothing was.
  pub async fn release_values(&self, namespace: &str, name: &str, revision: u32) -> Result<String> {
    let stored = self.stored_release(namespace, name, revision).await?;
    values_text(&stored.config, &stored.chart.values)
  }

  pub async fn release_manifest(&self, namespace: &str, name: &str, revision: u32) -> Result<String> {
    let stored = self.stored_release(namespace, name, revision).await?;
    Ok(stored.manifest.trim_start().to_string())
  }
}

fn values_text(set: &Value, defaults: &Value) -> Result<String> {
  let is_empty = |value: &Value| value.is_null() || value.as_object().is_some_and(serde_json::Map::is_empty);
  let set = if is_empty(set) {
    "# Nothing is set for this release.\n".to_string()
  } else {
    format!("# Set for this release\n{}", crate::yaml::to_string(set)?)
  };
  if is_empty(defaults) {
    return Ok(set);
  }
  Ok(format!(
    "{set}\n---\n# Defaults of the chart\n{}",
    crate::yaml::to_string(defaults)?
  ))
}

async fn helm(session: &ClusterSession, arguments: &[&str]) -> Result<()> {
  let mut helm = tokio::process::Command::from(helm_cmd());
  if let Some(kubeconfig) = &session.kubeconfig {
    helm.arg("--kubeconfig").arg(kubeconfig);
  }
  if let Some(context) = &session.context {
    helm.arg("--kube-context").arg(context);
  }
  let output = helm.args(arguments).kill_on_drop(true).output().await;
  let output = output.map_err(|err| match err.kind() {
    std::io::ErrorKind::NotFound => anyhow!("Helm isn't installed. Install it, or set its path in Settings, Tools"),
    _ => err.into(),
  })?;
  if output.status.success() {
    return Ok(());
  }
  let why = String::from_utf8_lossy(&output.stderr);
  bail!("{}", why.trim().trim_start_matches("Error: "))
}

/// Make a release what it was at `revision`, as a new revision.
pub async fn roll_back_release(session: &ClusterSession, namespace: &str, name: &str, revision: u32) -> Result<()> {
  let revision = revision.to_string();
  helm(session, &["rollback", "--namespace", namespace, "--", name, &revision]).await
}

pub async fn uninstall_release(session: &ClusterSession, namespace: &str, name: &str) -> Result<()> {
  helm(session, &["uninstall", "--namespace", namespace, "--", name]).await
}

#[cfg(test)]
mod tests {
  use std::io::Write;

  use super::*;
  use serde_json::json;

  #[test]
  fn releases_are_read_compressed_or_not() {
    let release = json!({
      "chart": { "metadata": { "name": "web", "appVersion": "1.2" } },
      "config": { "replicas": 2 },
    });
    let plain = BASE64_STANDARD.encode(release.to_string());
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(release.to_string().as_bytes()).unwrap();
    let packed = BASE64_STANDARD.encode(gzip.finish().unwrap());
    for data in [plain, packed] {
      let stored = decode(data.as_bytes()).unwrap();
      assert_eq!(stored.chart.metadata.app_version, "1.2");
      assert_eq!(stored.config["replicas"], 2);
    }
    assert!(decode(b"nonsense!").is_err());
  }

  #[test]
  fn manifests_name_their_objects() {
    let manifest = "---\n# Source: web/a.yaml\nkind: Service\nmetadata:\n  name: web\n---\n# empty\n---\n\
                    kind: Role\nmetadata:\n  name: reader\n  namespace: other\n";
    let object = |kind: &str, name: &str, namespace: &str| HelmObject {
      kind: kind.into(),
      name: name.into(),
      namespace: namespace.into(),
    };
    assert_eq!(
      objects_of(manifest, "shop"),
      [object("Service", "web", "shop"), object("Role", "reader", "other")]
    );
  }

  #[test]
  fn going_back_skips_what_failed() {
    let revision = |number, status: &str| HelmRevision {
      number,
      status: status.into(),
      created: None,
    };
    let release = |history| HelmRelease {
      name: "web".into(),
      namespace: "shop".into(),
      chart: String::new(),
      chart_version: String::new(),
      app_version: String::new(),
      description: String::new(),
      outcome: String::new(),
      updated: Age::default(),
      notes: String::new(),
      objects: Vec::new(),
      history,
    };
    let broken = release(vec![
      revision(8, "superseded"),
      revision(9, "failed"),
      revision(10, "failed"),
    ]);
    assert_eq!((broken.revision(), broken.previous()), (10, Some(8)));
    assert_eq!(release(vec![revision(1, "deployed")]).previous(), None);
  }

  #[test]
  fn values_say_where_they_come_from() {
    let text = values_text(&json!({}), &json!({ "port": 80 })).unwrap();
    assert!(text.starts_with("# Nothing is set"));
    assert!(text.contains("# Defaults of the chart\nport: 80"), "{text}");
  }
}
