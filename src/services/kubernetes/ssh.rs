//! Adds nodes to the current cluster over SSH.

use std::io::Write as _;
use std::path::Path;

use dockside_core::files::replace_file;
use dockside_core::kubernetes::{Distro, NewNode, SshHost, join_node};
use dockside_core::platform::get_config_dir;
use gpui_kit::App;

use crate::services::{Tokio, finish_operation, report_failure, start_task};
use crate::state::{HostEntry, SettingsChanged, docker_state, settings_state};

/// The server nodes were last added with to the cluster of `context`.
pub fn last_server(context: &str, cx: &App) -> Option<HostEntry> {
  let settings = &settings_state(cx).read(cx).settings;
  settings.cluster_hosts.get(context)?.last().cloned()
}

fn remember_server(context: String, server: &SshHost, cx: &mut App) {
  let entry = HostEntry {
    name: server.address.clone(),
    address: server.address.clone(),
    user: server.user.clone(),
    port: server.port,
    identity_file: server.key_file.clone().unwrap_or_default(),
  };
  settings_state(cx).update(cx, |state, cx| {
    let hosts = state.settings.cluster_hosts.entry(context).or_default();
    hosts.retain(|host| host.address != entry.address);
    hosts.push(entry);
    if let Err(err) = state.settings.save() {
      tracing::warn!("Couldn't remember the server: {err}");
    }
    cx.emit(SettingsChanged::SettingsUpdated);
  });
}

/// The log of earlier versions has the tokens they joined nodes with.
fn without_secrets(log: &str) -> String {
  let mut clean = String::with_capacity(log.len());
  for line in log.lines() {
    let secret = ["K3S_TOKEN=", "--token ", "--certificate-key "]
      .iter()
      .filter_map(|name| line.find(name).map(|at| at + name.len()))
      .min();
    match secret {
      Some(at) if !line[at..].starts_with("<removed>") => {
        clean.push_str(&line[..at]);
        clean.push_str("<removed>");
      }
      _ => clean.push_str(line),
    }
    clean.push('\n');
  }
  clean
}

/// Note what is done on other computers.
fn record(log: &Path, host: &SshHost, what: &str) -> anyhow::Result<()> {
  if let Some(folder) = log.parent() {
    std::fs::create_dir_all(folder)?;
  }
  if let Ok(earlier) = std::fs::read_to_string(log) {
    let clean = without_secrets(&earlier);
    if clean != earlier {
      replace_file(log, clean.as_bytes())?;
    }
  }
  let mut log = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
  let now = jiff::Timestamp::now();
  writeln!(log, "{now}  {}@{}:{}  {what}", host.user, host.address, host.port)?;
  Ok(())
}

pub fn add_node(distro: Distro, node: NewNode, cx: &mut App) {
  let state = docker_state(cx).read(cx);
  let is_there = state
    .nodes
    .iter()
    .any(|known| known.name == node.machine.address || known.internal_ip.as_ref() == Some(&node.machine.address));
  let context = state.current_kube_context_name();
  if is_there {
    report_failure(
      format!("{} is a node of this cluster already", node.machine.address),
      cx,
    );
    return;
  }
  if let Some(context) = context {
    remember_server(context, &node.server, cx);
  }
  let address = node.machine.address.clone();
  let task = start_task(cx, format!("Adding {address} to the cluster"));
  let work = Tokio::spawn(cx, async move {
    let log = |host: &SshHost, what: &str| {
      if let Err(err) = record(&get_config_dir().join("audit.log"), host, what) {
        tracing::warn!("Couldn't write the audit log: {err:#}");
      }
    };
    join_node(distro, &node, log).await
  });
  finish_operation(
    cx,
    task,
    work,
    format!("{address} is set up and joins shortly"),
    format!("Couldn't add {address}"),
    |(), cx| super::cluster::refresh_nodes(cx),
  );
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn tokens_leave_the_log() {
    let log = "t  root@a:22  ::  curl x | K3S_URL=u K3S_TOKEN='s3cret' sh -\n\
               t  root@b:22  ::  sudo kubeadm join a --token s3.cret --discovery x\n\
               t  root@a:22  ::  sudo cat /var/lib/rancher/k3s/server/node-token\n";
    let clean = without_secrets(log);
    assert!(!clean.contains("s3"), "{clean}");
    assert_eq!(clean.lines().count(), 3);
    assert!(clean.ends_with("node-token\n"));
    assert_eq!(without_secrets(&clean), clean);
  }

  #[test]
  fn earlier_logs_are_cleaned_when_written_to() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("audit.log");
    std::fs::write(&log, "K3S_TOKEN='s3cret' sh -\n").unwrap();
    let host = SshHost {
      address: "10.0.0.5".into(),
      user: "root".into(),
      port: 22,
      key_file: None,
    };
    record(&log, &host, "install k3s").unwrap();
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(!text.contains("s3cret"));
    assert!(text.trim_end().ends_with("root@10.0.0.5:22  install k3s"));
  }
}
