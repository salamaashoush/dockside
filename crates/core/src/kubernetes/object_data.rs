//! The keys and values of config maps and secrets.

use std::collections::BTreeMap;

use anyhow::{Context as _, Result, bail};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use k8s_openapi::api::core::v1::{ConfigMap, Secret};
use kube::Api;
use kube::api::{Patch, PatchParams};
use serde_json::{Value, json};

use super::{K8sKind, KubeClient};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataValue {
  Text(String),
  Binary(Vec<u8>),
}

impl DataValue {
  pub fn from_bytes(bytes: Vec<u8>) -> Self {
    let is_text = |c: char| !c.is_control() || matches!(c, '\n' | '\t' | '\r');
    match String::from_utf8(bytes) {
      Ok(text) if text.chars().all(is_text) => Self::Text(text),
      Ok(text) => Self::Binary(text.into_bytes()),
      Err(err) => Self::Binary(err.into_bytes()),
    }
  }

  pub fn bytes(&self) -> &[u8] {
    match self {
      Self::Text(text) => text.as_bytes(),
      Self::Binary(bytes) => bytes,
    }
  }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectData {
  pub entries: BTreeMap<String, DataValue>,
  /// The cluster refuses every change.
  pub is_immutable: bool,
  /// Which state of the object this is.
  version: Option<String>,
}

/// What to do to keys. `None` removes one.
pub type DataChanges = BTreeMap<String, Option<DataValue>>;

/// Refuse keys the cluster would.
pub fn check_key(key: &str) -> Result<(), String> {
  let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
  if key.is_empty() || key.len() > 253 || matches!(key, "." | "..") || !key.bytes().all(is_allowed) {
    return Err("Use letters, digits, dashes, dots and underscores".into());
  }
  Ok(())
}

/// Only what changes is sent, so that whatever else happened to the object
/// stays.
fn patch_of(kind: K8sKind, changes: &DataChanges, version: Option<&String>) -> Value {
  let encoded = |value: &DataValue| Value::String(BASE64_STANDARD.encode(value.bytes()));
  let mut patch = json!({ "metadata": { "resourceVersion": version } });
  let mut data = serde_json::Map::new();
  let mut binary = serde_json::Map::new();
  for (key, value) in changes {
    if kind == K8sKind::Secret {
      data.insert(key.clone(), value.as_ref().map_or(Value::Null, encoded));
      continue;
    }
    // Config maps keep text and the rest apart, and a key may be in one only.
    let (text, other) = match value {
      Some(DataValue::Text(text)) => (Value::String(text.clone()), Value::Null),
      Some(value @ DataValue::Binary(_)) => (Value::Null, encoded(value)),
      None => (Value::Null, Value::Null),
    };
    data.insert(key.clone(), text);
    binary.insert(key.clone(), other);
  }
  patch["data"] = Value::Object(data);
  if !binary.is_empty() {
    patch["binaryData"] = Value::Object(binary);
  }
  patch
}

impl KubeClient {
  pub async fn read_data(&self, kind: K8sKind, name: &str, namespace: &str) -> Result<ObjectData> {
    match kind {
      K8sKind::Secret => {
        let secrets: Api<Secret> = Api::namespaced(self.client.clone(), namespace);
        let secret = secrets.get(name).await?;
        let entries = secret.data.unwrap_or_default().into_iter();
        Ok(ObjectData {
          entries: entries
            .map(|(key, value)| (key, DataValue::from_bytes(value.0)))
            .collect(),
          is_immutable: secret.immutable.unwrap_or_default(),
          version: secret.metadata.resource_version,
        })
      }
      K8sKind::ConfigMap => {
        let maps: Api<ConfigMap> = Api::namespaced(self.client.clone(), namespace);
        let map = maps.get(name).await?;
        let text = map.data.unwrap_or_default().into_iter();
        let text = text.map(|(key, value)| (key, DataValue::Text(value)));
        let binary = map.binary_data.unwrap_or_default().into_iter();
        let binary = binary.map(|(key, value)| (key, DataValue::Binary(value.0)));
        Ok(ObjectData {
          entries: text.chain(binary).collect(),
          is_immutable: map.immutable.unwrap_or_default(),
          version: map.metadata.resource_version,
        })
      }
      other => bail!("{other:?} has no data"),
    }
  }

  /// Change keys of what `read` was read from, unless something else changed
  /// it since.
  pub async fn change_data(
    &self,
    kind: K8sKind,
    name: &str,
    namespace: &str,
    changes: &DataChanges,
    read: &ObjectData,
  ) -> Result<()> {
    let patch = Patch::Merge(patch_of(kind, changes, read.version.as_ref()));
    let params = PatchParams::default();
    let result = match kind {
      K8sKind::Secret => {
        let secrets: Api<Secret> = Api::namespaced(self.client.clone(), namespace);
        secrets.patch(name, &params, &patch).await.map(drop)
      }
      K8sKind::ConfigMap => {
        let maps: Api<ConfigMap> = Api::namespaced(self.client.clone(), namespace);
        maps.patch(name, &params, &patch).await.map(drop)
      }
      other => bail!("{other:?} has no data"),
    };
    match result {
      Err(kube::Error::Api(status)) if status.code == 409 => {
        bail!("Something else changed it in the meantime. Reload to see how it is now")
      }
      result => result.context("the cluster refused"),
    }
  }
}

/// Who the first certificate in `text` is for, and until when.
pub fn describe_certificate(text: &str) -> Option<(String, jiff::Timestamp)> {
  let at = text.find("-----BEGIN CERTIFICATE-----")?;
  let (_, pem) = x509_parser::pem::parse_x509_pem(&text.as_bytes()[at..]).ok()?;
  let certificate = pem.parse_x509().ok()?;
  let subject = certificate.subject();
  let name = subject.iter_common_name().next().and_then(|name| name.as_str().ok());
  let name = name.map_or_else(|| subject.to_string(), str::to_string);
  let until = certificate.validity().not_after.timestamp();
  Some((name, crate::time::from_unix(until)?))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_changes_are_sent_and_removed_keys_are_named() {
    let changes = DataChanges::from([
      ("a".to_string(), Some(DataValue::Text("1".into()))),
      ("b".to_string(), None),
      ("c".to_string(), Some(DataValue::Binary(vec![0, 255]))),
    ]);
    let patch = patch_of(K8sKind::ConfigMap, &changes, Some(&"7".to_string()));
    assert_eq!(
      patch,
      json!({
        "metadata": { "resourceVersion": "7" },
        "data": { "a": "1", "b": null, "c": null },
        "binaryData": { "a": null, "b": null, "c": "AP8=" },
      })
    );
    let patch = patch_of(K8sKind::Secret, &changes, None);
    assert_eq!(patch["data"], json!({ "a": "MQ==", "b": null, "c": "AP8=" }));
    assert_eq!(patch.get("binaryData"), None);
  }

  #[test]
  fn text_is_told_from_the_rest() {
    assert_eq!(
      DataValue::from_bytes(b"a\r\n\tb".to_vec()),
      DataValue::Text("a\r\n\tb".into())
    );
    assert_eq!(DataValue::from_bytes(vec![1, 2]), DataValue::Binary(vec![1, 2]));
    assert_eq!(DataValue::from_bytes(vec![0xff]), DataValue::Binary(vec![0xff]));
  }

  #[test]
  fn keys_are_what_the_cluster_takes() {
    assert!(check_key("app.properties").is_ok());
    assert!(check_key("_A-1").is_ok());
    for wrong in ["", "..", "a b", "a/b", "é"] {
      assert!(check_key(wrong).is_err(), "{wrong}");
    }
  }

  #[test]
  fn certificates_say_who_and_until_when() {
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.distinguished_name.push(rcgen::DnType::CommonName, "acme-ca");
    params.not_after = rcgen::date_time_ymd(2030, 1, 2);
    let pem = params.self_signed(&key).unwrap().pem();
    let (name, until) = describe_certificate(&format!("# note\n{pem}")).unwrap();
    assert_eq!(name, "acme-ca");
    assert!(until.to_string().starts_with("2030-01-02"));
    assert_eq!(describe_certificate("-----BEGIN CERTIFICATE-----\nnope"), None);
  }
}
