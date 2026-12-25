//! Robust kubeconfig reader/writer.
//!
//! Mirrors how `kubectl`/Lens handle configs: the read set is the full
//! `$KUBECONFIG` list (or the settings override, else `~/.kube/config`,
//! else known distro paths). Each context/cluster/user remembers the
//! file it lives in; edits and deletes rewrite that file, new entries go
//! to the first file (the "primary"). Writes are atomic (temp file in
//! the same dir + rename) with a one-time `<file>.dockside.bak` backup,
//! and unknown YAML keys are preserved because we mutate a
//! `serde_json::Value` tree rather than the typed `kube` struct.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use serde_json::{Map, Value};

use super::diagnostics::first_existing_known_kubeconfig;

/// One context as shown in the Clusters view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextEntry {
  pub name: String,
  pub cluster: String,
  pub user: String,
  pub namespace: Option<String>,
  pub server: String,
  pub is_current: bool,
  /// Absolute path of the kubeconfig file this context is defined in.
  pub origin: String,
}

/// Auth method for a manually added cluster.
#[derive(Debug, Clone)]
pub enum AuthMethod {
  /// Bearer token.
  Token(String),
  /// Client certificate (PEM) + key (PEM).
  ClientCert { cert_pem: String, key_pem: String },
  /// Exec credential plugin (aws-iam-authenticator, gke-gcloud-auth-plugin…).
  Exec {
    command: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
  },
}

/// Fields for the manual "Add cluster" form.
#[derive(Debug, Clone)]
pub struct NewCluster {
  pub context_name: String,
  pub server: String,
  /// PEM CA bundle (optional). Ignored when `insecure`.
  pub ca_pem: Option<String>,
  pub insecure: bool,
  pub namespace: Option<String>,
  pub auth: AuthMethod,
}

/// Ordered set of kubeconfig files. `files[0]` is the write target for
/// new entries and `current-context`.
pub struct Kubeconfigs {
  files: Vec<PathBuf>,
}

impl Kubeconfigs {
  /// Discover the kubeconfig file set with `kubectl` precedence. `custom`
  /// replaces the search.
  #[must_use]
  pub fn discover(custom: Option<&Path>) -> Self {
    if let Some(path) = custom {
      return Self {
        files: vec![path.to_path_buf()],
      };
    }

    let mut files: Vec<PathBuf> = Vec::new();
    if let Ok(env) = std::env::var("KUBECONFIG") {
      let sep = if cfg!(windows) { ';' } else { ':' };
      for p in env.split(sep).filter(|s| !s.is_empty()) {
        files.push(PathBuf::from(p));
      }
    }
    if files.is_empty()
      && let Some(home) = dirs::home_dir()
    {
      files.push(home.join(".kube").join("config"));
    }
    // Append known distro paths (k3s/kubeadm/microk8s) so a fresh box
    // with only /etc/rancher/k3s/k3s.yaml still lists something. The
    // first entry stays the primary write target.
    if let Some(distro) = first_existing_known_kubeconfig()
      && !files.contains(&distro)
    {
      files.push(distro);
    }
    Self { files }
  }

  /// File new entries + `current-context` are written to.
  #[must_use]
  pub fn primary(&self) -> PathBuf {
    self
      .files
      .first()
      .cloned()
      .unwrap_or_else(|| dirs::home_dir().map_or_else(|| PathBuf::from("config"), |h| h.join(".kube").join("config")))
  }

  fn existing(&self) -> Vec<PathBuf> {
    self.files.iter().filter(|p| p.exists()).cloned().collect()
  }

  /// Merged context list (with origin file + resolved server) and the
  /// effective `current-context` (first file that declares one wins).
  #[must_use]
  pub fn list(&self) -> (Vec<ContextEntry>, Option<String>) {
    let mut server_by_cluster: HashMap<String, String> = HashMap::new();
    let mut current: Option<String> = None;
    let mut docs: Vec<(PathBuf, Value)> = Vec::new();

    for path in self.existing() {
      let doc = match load_doc(&path) {
        Ok(d) => d,
        Err(e) => {
          tracing::warn!("Skipping unreadable kubeconfig {}: {e}", path.display());
          continue;
        }
      };
      for c in seq(&doc, "clusters") {
        let Some(name) = c.get("name").and_then(Value::as_str) else {
          continue;
        };
        let server = c
          .get("cluster")
          .and_then(|m| m.get("server"))
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        server_by_cluster.entry(name.to_string()).or_insert(server);
      }
      if current.is_none()
        && let Some(cc) = doc.get("current-context").and_then(Value::as_str)
        && !cc.is_empty()
      {
        current = Some(cc.to_string());
      }
      docs.push((path, doc));
    }

    let mut out: Vec<ContextEntry> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (path, doc) in &docs {
      for c in seq(doc, "contexts") {
        let Some(name) = c.get("name").and_then(Value::as_str) else {
          continue;
        };
        if !seen.insert(name.to_string()) {
          continue; // first file wins, like kubectl merge
        }
        let ctx = c.get("context");
        let cluster = ctx
          .and_then(|m| m.get("cluster"))
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let user = ctx
          .and_then(|m| m.get("user"))
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let namespace = ctx
          .and_then(|m| m.get("namespace"))
          .and_then(Value::as_str)
          .map(ToString::to_string);
        out.push(ContextEntry {
          name: name.to_string(),
          server: server_by_cluster.get(&cluster).cloned().unwrap_or_default(),
          cluster,
          user,
          namespace,
          is_current: current.as_deref() == Some(name),
          origin: path.to_string_lossy().into_owned(),
        });
      }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    (out, current)
  }

  /// Path of the file that defines `ctx`, else the primary.
  fn origin_of(&self, ctx: &str) -> PathBuf {
    for path in self.existing() {
      if let Ok(doc) = load_doc(&path)
        && seq(&doc, "contexts")
          .iter()
          .any(|c| c.get("name").and_then(Value::as_str) == Some(ctx))
      {
        return path;
      }
    }
    self.primary()
  }

  /// Set `current-context` in the primary file.
  pub fn set_current(&self, ctx: &str) -> Result<()> {
    let path = self.primary();
    let mut doc = load_doc(&path)?;
    set_key(&mut doc, "current-context", Value::String(ctx.to_string()));
    save_doc(&path, &doc)
  }

  /// Delete a context (only the context stanza, like `kubectl
  /// config delete-context`). Clears `current-context` if it pointed here.
  pub fn remove_context(&self, ctx: &str) -> Result<()> {
    let path = self.origin_of(ctx);
    let mut doc = load_doc(&path)?;
    remove_named(&mut doc, "contexts", ctx);
    if doc.get("current-context").and_then(Value::as_str) == Some(ctx) {
      set_key(&mut doc, "current-context", Value::String(String::new()));
    }
    save_doc(&path, &doc)
  }

  /// Rename and/or repoint a context's namespace/user/cluster. An empty
  /// namespace takes it away.
  pub fn edit_context(
    &self,
    old_name: &str,
    new_name: &str,
    namespace: Option<&str>,
    user: Option<&str>,
    cluster: Option<&str>,
  ) -> Result<()> {
    if new_name != old_name && self.has("contexts", new_name)? {
      return Err(anyhow!("there is already a context named {new_name}"));
    }
    let path = self.origin_of(old_name);
    let mut doc = load_doc(&path)?;
    {
      let list = seq_mut(&mut doc, "contexts");
      let entry = list
        .iter_mut()
        .find(|c| c.get("name").and_then(Value::as_str) == Some(old_name))
        .ok_or_else(|| anyhow!("context '{old_name}' not found in {}", path.display()))?;
      if let Value::Object(m) = entry {
        m.insert("name".into(), Value::String(new_name.to_string()));
        let inner = m.entry("context").or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(cm) = inner {
          match namespace {
            None => {}
            Some("") => {
              cm.remove("namespace");
            }
            Some(ns) => {
              cm.insert("namespace".into(), Value::String(ns.to_string()));
            }
          }
          if let Some(u) = user {
            cm.insert("user".into(), Value::String(u.to_string()));
          }
          if let Some(cl) = cluster {
            cm.insert("cluster".into(), Value::String(cl.to_string()));
          }
        }
      }
    }
    if doc.get("current-context").and_then(Value::as_str) == Some(old_name) {
      set_key(&mut doc, "current-context", Value::String(new_name.to_string()));
    }
    save_doc(&path, &doc)
  }

  /// Add a cluster/user/context built from the manual form to the primary
  /// file (creating it if absent).
  pub fn add(&self, n: &NewCluster) -> Result<()> {
    if n.context_name.trim().is_empty() {
      return Err(anyhow!("context name is required"));
    }
    if n.server.trim().is_empty() {
      return Err(anyhow!("server URL is required"));
    }
    let path = self.primary();
    let mut doc = load_doc(&path)?;

    let cluster_name = n.context_name.clone();
    let user_name = format!("{}-user", n.context_name);
    for (kind, name) in [
      ("contexts", &n.context_name),
      ("clusters", &cluster_name),
      ("users", &user_name),
    ] {
      if self.has(kind, name)? {
        return Err(anyhow!("your kubeconfig already has {name} under {kind}"));
      }
    }

    let mut cluster_map = Map::new();
    cluster_map.insert("server".into(), Value::String(n.server.clone()));
    if n.insecure {
      cluster_map.insert("insecure-skip-tls-verify".into(), Value::Bool(true));
    } else if let Some(ca) = &n.ca_pem
      && !ca.trim().is_empty()
    {
      use base64::Engine;
      let b64 = base64::engine::general_purpose::STANDARD.encode(ca.as_bytes());
      cluster_map.insert("certificate-authority-data".into(), Value::String(b64));
    }
    upsert_named(
      &mut doc,
      "clusters",
      &cluster_name,
      "cluster",
      Value::Object(cluster_map),
    );

    let user_map = build_user(&n.auth);
    upsert_named(&mut doc, "users", &user_name, "user", user_map);

    let mut ctx_map = Map::new();
    ctx_map.insert("cluster".into(), Value::String(cluster_name));
    ctx_map.insert("user".into(), Value::String(user_name));
    if let Some(ns) = &n.namespace
      && !ns.trim().is_empty()
    {
      ctx_map.insert("namespace".into(), Value::String(ns.clone()));
    }
    upsert_named(&mut doc, "contexts", &n.context_name, "context", Value::Object(ctx_map));

    ensure_header(&mut doc);
    save_doc(&path, &doc)
  }

  /// Whether any of the files has an entry with this name.
  fn has(&self, kind: &str, name: &str) -> Result<bool> {
    for path in &self.files {
      if find_named(&load_doc(path)?, kind, name).is_some() {
        return Ok(true);
      }
    }
    Ok(false)
  }

  /// Copy every cluster, user and context from `src` into the primary file and
  /// return the names the contexts have there.
  ///
  /// Distributions like to call everything `default`, so names clash easily.
  /// What is there already stays as it is: a different entry with a name that
  /// is taken gets the file's name added to its own.
  pub fn import_file(&self, src: &Path) -> Result<Vec<String>> {
    if !src.is_file() {
      return Err(anyhow!("{} is not a file", src.display()));
    }
    let source = load_doc(src).with_context(|| format!("reading {}", src.display()))?;
    let folder = src.parent().unwrap_or(Path::new("."));
    let suffix = src
      .file_stem()
      .map(|stem| stem.to_string_lossy().trim_start_matches('.').to_string())
      .unwrap_or_default();
    let path = self.primary();
    let mut target = load_doc(&path)?;

    // Contexts refer to the others by name, so they come last.
    let mut renamed: HashMap<(&str, String), String> = HashMap::new();
    let mut contexts = Vec::new();
    for (kind, inner) in [("clusters", "cluster"), ("users", "user"), ("contexts", "context")] {
      for item in seq(&source, kind) {
        let Some(name) = item.get("name").and_then(Value::as_str) else {
          continue;
        };
        let mut payload = item.get(inner).cloned().unwrap_or(Value::Object(Map::new()));
        if kind == "contexts" {
          for (field, kind) in [("cluster", "clusters"), ("user", "users")] {
            let new = payload
              .get(field)
              .and_then(Value::as_str)
              .and_then(|old| renamed.get(&(kind, old.to_string())));
            if let Some(new) = new.cloned() {
              set_key(&mut payload, field, Value::String(new));
            }
          }
        } else {
          make_absolute(&mut payload, folder);
        }

        let existing = find_named(&target, kind, name).and_then(|entry| entry.get(inner));
        let taken = match existing {
          Some(existing) => *existing != payload,
          None => self.has(kind, name)?,
        };
        let mut chosen = name.to_string();
        if taken {
          let base = format!("{name}-{suffix}");
          chosen.clone_from(&base);
          let mut number = 2;
          // Importing the same file again finds the entry from last time.
          while find_named(&target, kind, &chosen)
            .map_or(self.has(kind, &chosen)?, |entry| entry.get(inner) != Some(&payload))
          {
            chosen = format!("{base}-{number}");
            number += 1;
          }
          renamed.insert((kind, name.to_string()), chosen.clone());
        }
        upsert_named(&mut target, kind, &chosen, inner, payload);
        if kind == "contexts" {
          contexts.push(chosen);
        }
      }
    }
    if contexts.is_empty() {
      return Err(anyhow!("{} has no contexts", src.display()));
    }
    ensure_header(&mut target);
    save_doc(&path, &target)?;
    Ok(contexts)
  }
}

fn find_named<'a>(doc: &'a Value, kind: &str, name: &str) -> Option<&'a Value> {
  seq(doc, kind)
    .into_iter()
    .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
}

/// Paths in a kubeconfig are relative to its folder, so they have to be made
/// absolute before the entry moves to another file.
fn make_absolute(payload: &mut Value, folder: &Path) {
  for field in ["certificate-authority", "client-certificate", "client-key", "tokenFile"] {
    let Some(path) = payload.get(field).and_then(Value::as_str) else {
      continue;
    };
    if Path::new(path).is_relative() {
      let absolute = folder.join(path).display().to_string();
      set_key(payload, field, Value::String(absolute));
    }
  }
}

fn build_user(auth: &AuthMethod) -> Value {
  let mut m = Map::new();
  match auth {
    AuthMethod::Token(t) => {
      m.insert("token".into(), Value::String(t.clone()));
    }
    AuthMethod::ClientCert { cert_pem, key_pem } => {
      use base64::Engine;
      let enc = |s: &str| base64::engine::general_purpose::STANDARD.encode(s.as_bytes());
      m.insert("client-certificate-data".into(), Value::String(enc(cert_pem)));
      m.insert("client-key-data".into(), Value::String(enc(key_pem)));
    }
    AuthMethod::Exec { command, args, env } => {
      let mut exec = Map::new();
      exec.insert(
        "apiVersion".into(),
        Value::String("client.authentication.k8s.io/v1beta1".into()),
      );
      exec.insert("command".into(), Value::String(command.clone()));
      if !args.is_empty() {
        exec.insert(
          "args".into(),
          Value::Array(args.iter().cloned().map(Value::String).collect()),
        );
      }
      if !env.is_empty() {
        let seq = env
          .iter()
          .map(|(k, v)| {
            let mut em = Map::new();
            em.insert("name".into(), Value::String(k.clone()));
            em.insert("value".into(), Value::String(v.clone()));
            Value::Object(em)
          })
          .collect();
        exec.insert("env".into(), Value::Array(seq));
      }
      m.insert("exec".into(), Value::Object(exec));
    }
  }
  Value::Object(m)
}

// ---- document helpers (preserve unknown keys) ----------------------

fn load_doc(path: &Path) -> Result<Value> {
  if !path.exists() {
    let mut m = Map::new();
    m.insert("apiVersion".into(), Value::String("v1".into()));
    m.insert("kind".into(), Value::String("Config".into()));
    m.insert("clusters".into(), Value::Array(vec![]));
    m.insert("contexts".into(), Value::Array(vec![]));
    m.insert("users".into(), Value::Array(vec![]));
    return Ok(Value::Object(m));
  }
  let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
  let val: Value = crate::yaml::from_str(&text).with_context(|| format!("parsing {} as YAML", path.display()))?;
  if !val.is_object() {
    return Err(anyhow!("{} is not a kubeconfig mapping", path.display()));
  }
  Ok(val)
}

/// Backup once, then write atomically via a temp file in the same dir.
/// Writes through a symlinked config and keeps the file's permissions: these
/// files hold cluster credentials.
fn save_doc(path: &Path, doc: &Value) -> Result<()> {
  let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
  let path = resolved.as_path();
  if let Some(dir) = path.parent()
    && !dir.as_os_str().is_empty()
  {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
  }
  if path.exists() {
    let bak = path.with_extension("dockside.bak");
    if !bak.exists() {
      std::fs::copy(path, &bak).with_context(|| format!("backing up to {}", bak.display()))?;
    }
  }
  let yaml = crate::yaml::to_string(doc).context("serializing kubeconfig")?;
  let fname = path
    .file_name()
    .map_or_else(|| "config".to_string(), |f| f.to_string_lossy().into_owned());
  let tmp = path.with_file_name(format!(".{fname}.dockside.tmp"));
  write_private(&tmp, yaml.as_bytes()).with_context(|| format!("writing {}", tmp.display()))?;
  if let Ok(existing) = std::fs::metadata(path) {
    std::fs::set_permissions(&tmp, existing.permissions())
      .with_context(|| format!("setting permissions on {}", tmp.display()))?;
  }
  std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
  Ok(())
}

/// Write a file only its owner can read.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
  use std::io::Write;
  let mut options = std::fs::OpenOptions::new();
  options.write(true).create(true).truncate(true);
  #[cfg(unix)]
  std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
  options.open(path)?.write_all(bytes)
}

fn seq<'a>(doc: &'a Value, key: &str) -> Vec<&'a Value> {
  doc
    .get(key)
    .and_then(Value::as_array)
    .map(|s| s.iter().collect())
    .unwrap_or_default()
}

fn seq_mut<'a>(doc: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
  let map = doc.as_object_mut().expect("kubeconfig root is a mapping");
  let entry = map.entry(key).or_insert_with(|| Value::Array(vec![]));
  if !entry.is_array() {
    *entry = Value::Array(vec![]);
  }
  entry.as_array_mut().unwrap()
}

fn set_key(doc: &mut Value, key: &str, val: Value) {
  if let Some(m) = doc.as_object_mut() {
    m.insert(key.to_string(), val);
  }
}

fn remove_named(doc: &mut Value, kind: &str, name: &str) {
  let list = seq_mut(doc, kind);
  list.retain(|c| c.get("name").and_then(Value::as_str) != Some(name));
}

/// Insert-or-replace a `{ name, <inner>: payload }` entry in `kind`.
fn upsert_named(doc: &mut Value, kind: &str, name: &str, inner: &str, payload: Value) {
  let list = seq_mut(doc, kind);
  let mut entry = Map::new();
  entry.insert("name".into(), Value::String(name.to_string()));
  entry.insert(inner.to_string(), payload);
  if let Some(slot) = list
    .iter_mut()
    .find(|c| c.get("name").and_then(Value::as_str) == Some(name))
  {
    *slot = Value::Object(entry);
  } else {
    list.push(Value::Object(entry));
  }
}

fn ensure_header(doc: &mut Value) {
  if let Some(m) = doc.as_object_mut() {
    m.entry("apiVersion").or_insert_with(|| Value::String("v1".into()));
    m.entry("kind").or_insert_with(|| Value::String("Config".into()));
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p
  }

  const SAMPLE: &str = r"
apiVersion: v1
kind: Config
current-context: alpha
clusters:
- name: alpha-cluster
  cluster:
    server: https://alpha:6443
contexts:
- name: alpha
  context:
    cluster: alpha-cluster
    user: alpha-user
    namespace: dev
users:
- name: alpha-user
  user:
    token: abc
custom-vendor-key: keep-me
";

  #[test]
  fn lists_with_origin_and_server() {
    let dir = std::env::temp_dir().join(format!("kc-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = write(&dir, "config", SAMPLE);
    let kc = Kubeconfigs { files: vec![f.clone()] };
    let (ctxs, current) = kc.list();
    assert_eq!(current.as_deref(), Some("alpha"));
    assert_eq!(ctxs.len(), 1);
    assert_eq!(ctxs[0].name, "alpha");
    assert_eq!(ctxs[0].server, "https://alpha:6443");
    assert_eq!(ctxs[0].namespace.as_deref(), Some("dev"));
    assert_eq!(ctxs[0].origin, f.to_string_lossy());
    std::fs::remove_dir_all(&dir).ok();
  }

  #[test]
  fn edit_remove_preserve_unknown_keys() {
    let dir = std::env::temp_dir().join(format!("kc-test2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = write(&dir, "config", SAMPLE);
    let kc = Kubeconfigs { files: vec![f.clone()] };

    kc.edit_context("alpha", "alpha", Some("prod"), None, None).unwrap();
    let body = std::fs::read_to_string(&f).unwrap();
    assert!(body.contains("custom-vendor-key"), "unknown keys must survive");
    assert!(body.contains("prod"));

    kc.remove_context("alpha").unwrap();
    let (ctxs, _) = kc.list();
    assert_eq!(ctxs, Vec::<ContextEntry>::new());
    assert!(f.with_extension("dockside.bak").exists(), "backup written");
    std::fs::remove_dir_all(&dir).ok();
  }

  #[test]
  fn add_and_import() {
    let dir = std::env::temp_dir().join(format!("kc-test3-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("config");
    let kc = Kubeconfigs { files: vec![f.clone()] };
    kc.add(&NewCluster {
      context_name: "edge".into(),
      server: "https://edge:6443".into(),
      ca_pem: None,
      insecure: true,
      namespace: Some("ns".into()),
      auth: AuthMethod::Token("tok".into()),
    })
    .unwrap();
    let (ctxs, _) = kc.list();
    assert_eq!(ctxs.len(), 1);
    assert_eq!(ctxs[0].name, "edge");
    assert_eq!(ctxs[0].server, "https://edge:6443");

    let src = write(&dir, "other", SAMPLE);
    let imported = kc.import_file(&src).unwrap();
    assert_eq!(imported, ["alpha"]);
    let (ctxs, _) = kc.list();
    assert_eq!(ctxs.len(), 2);
    std::fs::remove_dir_all(&dir).ok();
  }

  /// What a distribution writes that calls everything `default`.
  fn all_default(server: &str, token: &str) -> String {
    format!(
      "clusters:\n- name: default\n  cluster:\n    server: {server}\n    certificate-authority: ca.crt\n\
       users:\n- name: default\n  user:\n    token: {token}\n\
       contexts:\n- name: default\n  context:\n    cluster: default\n    user: default\n"
    )
  }

  #[test]
  fn importing_never_replaces_what_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let config = write(dir.path(), "config", &all_default("https://one:6443", "first"));
    let edge = write(dir.path(), "edge.yaml", &all_default("https://two:6443", "second"));
    let kc = Kubeconfigs {
      files: vec![config.clone()],
    };

    assert_eq!(kc.import_file(&edge).unwrap(), ["default-edge"]);
    assert_eq!(kc.import_file(&edge).unwrap(), ["default-edge"]);
    let (contexts, _) = kc.list();
    let server = |name: &str| contexts.iter().find(|c| c.name == name).unwrap().server.clone();
    assert_eq!(server("default"), "https://one:6443");
    assert_eq!(server("default-edge"), "https://two:6443");

    let doc = load_doc(&config).unwrap();
    let user = |name: &str| find_named(&doc, "users", name).unwrap()["user"]["token"].clone();
    assert_eq!(
      (user("default"), user("default-edge")),
      ("first".into(), "second".into())
    );
    let context = &find_named(&doc, "contexts", "default-edge").unwrap()["context"];
    assert_eq!(
      (&context["cluster"], &context["user"]),
      (&"default-edge".into(), &"default-edge".into())
    );
    let ca = &find_named(&doc, "clusters", "default-edge").unwrap()["cluster"]["certificate-authority"];
    assert_eq!(ca.as_str().unwrap(), dir.path().join("ca.crt").display().to_string());
  }

  #[test]
  fn names_that_are_taken_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let config = write(dir.path(), "config", SAMPLE);
    let kc = Kubeconfigs { files: vec![config] };
    let mut cluster = NewCluster {
      context_name: "alpha".into(),
      server: "https://other:6443".into(),
      ca_pem: None,
      insecure: false,
      namespace: None,
      auth: AuthMethod::Token("tok".into()),
    };
    assert!(kc.add(&cluster).is_err());
    cluster.context_name = "beta".into();
    kc.add(&cluster).unwrap();
    assert!(kc.edit_context("beta", "alpha", None, None, None).is_err());
    kc.edit_context("beta", "gamma", None, None, None).unwrap();
    assert!(kc.import_file(&dir.path().join("missing")).is_err());
  }

  #[cfg(unix)]
  #[test]
  fn saving_keeps_permissions_and_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = std::env::temp_dir().join(format!("kc-test4-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = write(&dir, "real", SAMPLE);
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.join("config");
    symlink(&target, &link).unwrap();

    Kubeconfigs {
      files: vec![link.clone()],
    }
    .set_current("beta")
    .unwrap();

    assert!(link.is_symlink());
    assert!(std::fs::read_to_string(&target).unwrap().contains("beta"));
    assert_eq!(target.metadata().unwrap().permissions().mode() & 0o777, 0o600);

    let fresh = dir.join("fresh");
    Kubeconfigs {
      files: vec![fresh.clone()],
    }
    .set_current("gamma")
    .unwrap();
    assert_eq!(fresh.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    std::fs::remove_dir_all(&dir).ok();
  }
}
