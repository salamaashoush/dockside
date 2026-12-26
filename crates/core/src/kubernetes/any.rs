//! Objects of any kind, including those that extensions add. The server says
//! which kinds there are, and what is worth knowing about each object, as it
//! does for `kubectl get`.

use anyhow::{Context as _, Result, anyhow};
use kube::Api;
use kube::api::{DeleteParams, PostParams};
use kube::core::{ApiResource, DynamicObject};
use kube::discovery::{Discovery, Scope, verbs};
use serde::Deserialize;
use serde_json::Value;

use super::{Age, KubeClient};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AnyKind {
  /// Empty for the oldest kinds, such as `Pod`.
  pub group: String,
  pub version: String,
  /// Such as `Certificate`.
  pub kind: String,
  plural: String,
  pub is_namespaced: bool,
}

impl AnyKind {
  /// Whether an extension brought it, rather than Kubernetes.
  pub fn is_custom(&self) -> bool {
    let is_own = matches!(
      self.group.as_str(),
      "" | "apps" | "batch" | "autoscaling" | "policy" | "extensions"
    );
    !is_own && !self.group.ends_with(".k8s.io")
  }

  fn resource(&self) -> ApiResource {
    let api_version = if self.group.is_empty() {
      self.version.clone()
    } else {
      format!("{}/{}", self.group, self.version)
    };
    ApiResource {
      group: self.group.clone(),
      version: self.version.clone(),
      api_version,
      kind: self.kind.clone(),
      plural: self.plural.clone(),
    }
  }

  fn api(&self, client: &KubeClient, namespace: &str) -> Api<DynamicObject> {
    let client = client.client.clone();
    if self.is_namespaced {
      Api::namespaced_with(client, namespace, &self.resource())
    } else {
      Api::all_with(client, &self.resource())
    }
  }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnyObject {
  pub kind: AnyKind,
  pub name: String,
  /// Empty for those of the whole cluster.
  pub namespace: String,
  pub age: Age,
  pub labels: Vec<(String, String)>,
  /// What the server finds worth knowing, by its titles.
  pub facts: Vec<(String, String)>,
  /// How many of the facts matter most. They come first.
  pub main_facts: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Table {
  column_definitions: Vec<Column>,
  #[serde(default)]
  rows: Option<Vec<Row>>,
}

#[derive(Deserialize)]
struct Column {
  name: String,
  #[serde(default)]
  priority: i32,
}

#[derive(Deserialize)]
struct Row {
  cells: Vec<Value>,
  object: Object,
}

#[derive(Deserialize)]
struct Object {
  metadata: kube::core::ObjectMeta,
}

fn text_of(value: &Value) -> String {
  match value {
    Value::Null => String::new(),
    Value::String(text) => text.clone(),
    other => other.to_string(),
  }
}

fn objects_of(table: Table, kind: &AnyKind) -> Vec<AnyObject> {
  let Table {
    column_definitions,
    rows,
  } = table;
  let rows = rows.unwrap_or_default().into_iter();
  rows
    .map(|row| {
      let known = |name: &str| matches!(name, "Name" | "Namespace" | "Age" | "Created At");
      let columns = column_definitions.iter().zip(&row.cells);
      let mut facts: Vec<(i32, String, String)> = columns
        .filter(|(column, _)| !known(&column.name))
        .map(|(column, value)| (column.priority, column.name.clone(), text_of(value)))
        .filter(|(_, _, value)| !value.is_empty())
        .collect();
      facts.sort_by_key(|(priority, ..)| *priority);
      let metadata = row.object.metadata;
      AnyObject {
        kind: kind.clone(),
        name: metadata.name.unwrap_or_default(),
        namespace: metadata.namespace.unwrap_or_default(),
        age: Age::since(metadata.creation_timestamp.map(|time| time.0)),
        labels: metadata.labels.unwrap_or_default().into_iter().collect(),
        main_facts: facts.iter().filter(|(priority, ..)| *priority == 0).count(),
        facts: facts.into_iter().map(|(_, name, value)| (name, value)).collect(),
      }
    })
    .collect()
}

impl KubeClient {
  /// Every kind that can be listed, those of extensions first.
  pub async fn list_kinds(&self) -> Result<Vec<AnyKind>> {
    let ask = || Discovery::new(self.client.clone()).exclude(&["metrics.k8s.io", "events.k8s.io"]);
    // One question, which older servers don't answer.
    let discovery = match ask().run_aggregated().await {
      Ok(discovery) => discovery,
      Err(_) => ask().run().await?,
    };
    let found = discovery
      .groups()
      .flat_map(kube::discovery::ApiGroup::recommended_resources);
    let mut kinds: Vec<AnyKind> = found
      .filter(|(_, can)| can.supports_operation(verbs::LIST))
      .map(|(resource, can)| AnyKind {
        group: resource.group,
        version: resource.version,
        kind: resource.kind,
        plural: resource.plural,
        is_namespaced: can.scope == Scope::Namespaced,
      })
      .collect();
    kinds.sort_by(|a, b| {
      let place = |kind: &AnyKind| (!kind.is_custom(), kind.kind.clone(), kind.group.clone());
      place(a).cmp(&place(b))
    });
    Ok(kinds)
  }

  pub async fn list_any(&self, kind: &AnyKind, namespace: Option<&str>) -> Result<Vec<AnyObject>> {
    let namespace = namespace.filter(|_| kind.is_namespaced);
    let api: Api<DynamicObject> = match namespace {
      Some(namespace) => kind.api(self, namespace),
      None => Api::all_with(self.client.clone(), &kind.resource()),
    };
    let request = hyper::Request::get(api.resource_url())
      // Extensions may answer with a plain list, which isn't understood here.
      .header(hyper::header::ACCEPT, "application/json;as=Table;v=v1;g=meta.k8s.io")
      .body(Vec::new())?;
    let table: Table = self.client.request(request).await?;
    Ok(objects_of(table, kind))
  }

  pub async fn any_yaml(&self, object: &AnyObject) -> Result<String> {
    let api = object.kind.api(self, &object.namespace);
    let mut found = api.get(&object.name).await?;
    // Long, and of use to nobody who reads it.
    found.metadata.managed_fields = None;
    crate::yaml::to_string(&found)
  }

  /// Replace an object, unless it changed since `yaml` was read.
  pub async fn apply_any_yaml(&self, object: &AnyObject, yaml: &str) -> Result<()> {
    let changed: DynamicObject = crate::yaml::from_str(yaml).context("this isn't an object")?;
    if changed.metadata.name.as_ref() != Some(&object.name) {
      return Err(anyhow!("its name can't be changed"));
    }
    let api = object.kind.api(self, &object.namespace);
    api.replace(&object.name, &PostParams::default(), &changed).await?;
    Ok(())
  }

  pub async fn delete_any(&self, kind: &AnyKind, name: &str, namespace: &str) -> Result<()> {
    kind.api(self, namespace).delete(name, &DeleteParams::default()).await?;
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn kind(group: &str) -> AnyKind {
    AnyKind {
      group: group.into(),
      version: "v1".into(),
      kind: "Certificate".into(),
      plural: "certificates".into(),
      is_namespaced: true,
    }
  }

  #[test]
  fn extensions_are_told_from_kubernetes() {
    for own in ["", "apps", "networking.k8s.io", "rbac.authorization.k8s.io"] {
      assert!(!kind(own).is_custom(), "{own}");
    }
    assert!(kind("cert-manager.io").is_custom());
    assert_eq!(kind("").resource().api_version, "v1");
    assert_eq!(kind("acme.io").resource().api_version, "acme.io/v1");
  }

  #[test]
  fn what_matters_most_comes_first() {
    let table = serde_json::from_value(serde_json::json!({
      "columnDefinitions": [
        { "name": "Name", "priority": 0 },
        { "name": "Issuer", "priority": 1 },
        { "name": "Ready", "priority": 0 },
        { "name": "Count", "priority": 0 },
        { "name": "Reason", "priority": 0 },
        { "name": "Age", "priority": 0 },
      ],
      "rows": [{
        "cells": ["web", "acme", "True", 3, null, "4d"],
        "object": { "metadata": { "name": "web", "namespace": "shop", "labels": { "a": "b" } } },
      }],
    }))
    .unwrap();
    let object = objects_of(table, &kind("cert-manager.io")).remove(0);
    let facts: Vec<_> = object
      .facts
      .iter()
      .map(|(name, value)| (name.as_str(), value.as_str()))
      .collect();
    assert_eq!(facts, [("Ready", "True"), ("Count", "3"), ("Issuer", "acme")]);
    assert_eq!(object.main_facts, 2);
    assert_eq!((object.name.as_str(), object.namespace.as_str()), ("web", "shop"));
  }

  #[test]
  fn no_objects_are_no_failure() {
    let table = serde_json::from_value(serde_json::json!({ "columnDefinitions": [], "rows": null })).unwrap();
    assert_eq!(objects_of(table, &kind("")), []);
  }
}
