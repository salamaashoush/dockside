//! Adds a machine to a cluster over SSH, for the distributions that can.

use std::process::Stdio;

use anyhow::{Context as _, Result, anyhow, bail};
use tokio::io::AsyncWriteExt;

use super::Distro;
use crate::files::shell_quote;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeRole {
  Worker,
  ControlPlane,
}

/// A computer the system's `ssh` can reach without asking for anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshHost {
  pub address: String,
  pub user: String,
  pub port: u16,
  /// Besides those `ssh` tries by itself.
  pub key_file: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewNode {
  pub machine: SshHost,
  pub role: NodeRole,
  /// Runs the cluster's API server already.
  pub server: SshHost,
  /// Where the new machine reaches the API server, for k3s.
  pub api: String,
}

impl Distro {
  pub const fn joins_over_ssh(self) -> bool {
    matches!(self, Self::K3s | Self::Kubeadm)
  }
}

/// Not every server has `sudo`, and root doesn't need it. Without a terminal
/// it can't ask for a password.
const AS_ROOT: &str = "set -e\nif [ \"$(id -u)\" = 0 ]; then as_root=; else as_root='sudo -n'; fi\n";

/// Prints what lets another machine in.
fn credential_script(distro: Distro, role: NodeRole) -> Result<String> {
  let script = match (distro, role) {
    (Distro::K3s, _) => "$as_root cat /var/lib/rancher/k3s/server/node-token",
    (Distro::Kubeadm, NodeRole::Worker) => "$as_root kubeadm token create --print-join-command",
    (Distro::Kubeadm, NodeRole::ControlPlane) => {
      "key=$($as_root kubeadm init phase upload-certs --upload-certs | tail -n 1)\n\
       join=$($as_root kubeadm token create --print-join-command)\n\
       echo \"$join --control-plane --certificate-key $key\""
    }
    (other, _) => bail!("{} can't be joined over SSH", other.label()),
  };
  Ok(format!("{AS_ROOT}{script}\n"))
}

fn join_script(distro: Distro, role: NodeRole, api: &str, credential: &str) -> Result<String> {
  let script = match distro {
    Distro::K3s => {
      let (api, token) = (shell_quote(api), shell_quote(credential));
      let run = match role {
        NodeRole::Worker => format!("K3S_URL={api} sh \"$installer\""),
        NodeRole::ControlPlane => format!("sh \"$installer\" server --server {api}"),
      };
      // Piping it into a shell would hide a failed download.
      format!(
        "export K3S_TOKEN={token}\ninstaller=$(mktemp)\n\
         curl -sfL https://get.k3s.io -o \"$installer\"\n{run}\nrm -f \"$installer\""
      )
    }
    // This is run as root, so take nothing but the command that was asked for.
    Distro::Kubeadm if credential.starts_with("kubeadm join ") && !credential.contains(['\n', ';', '|', '&']) => {
      format!("$as_root {credential}")
    }
    Distro::Kubeadm => bail!("the server didn't answer with a command to join it"),
    other => bail!("{} can't be joined over SSH", other.label()),
  };
  Ok(format!("{AS_ROOT}{script}\n"))
}

impl SshHost {
  fn arguments(&self) -> Vec<String> {
    let mut arguments: Vec<String> = [
      "-o",
      "BatchMode=yes",
      "-o",
      "StrictHostKeyChecking=accept-new",
      "-o",
      "ConnectTimeout=10",
      "-p",
    ]
    .map(String::from)
    .to_vec();
    arguments.push(self.port.to_string());
    if let Some(key) = &self.key_file {
      arguments.extend(["-i".into(), key.clone()]);
    }
    arguments.extend(["--".into(), format!("{}@{}", self.user, self.address)]);
    arguments
  }

  /// The script goes through standard input, so that secrets in it are in no
  /// list of processes.
  async fn run(&self, script: &str) -> Result<String> {
    let mut ssh = tokio::process::Command::new("ssh")
      .args(self.arguments())
      .args(["sh", "-s"])
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .kill_on_drop(true)
      .spawn()
      .context("couldn't start ssh")?;
    let mut input = ssh.stdin.take().context("ssh takes no input")?;
    // It fails when ssh ends early, which says why itself.
    input.write_all(script.as_bytes()).await.ok();
    drop(input);
    let output = ssh.wait_with_output().await?;
    if output.status.success() {
      return Ok(String::from_utf8_lossy(&output.stdout).trim().to_string());
    }
    let why = String::from_utf8_lossy(&output.stderr);
    let why = why.trim();
    if why.is_empty() {
      bail!("ssh ended with {}", output.status);
    }
    Err(anyhow!("{why}"))
  }
}

/// `log` is told what is about to be done where, without secrets.
pub async fn join_node(distro: Distro, node: &NewNode, log: impl Fn(&SshHost, &str)) -> Result<()> {
  let script = credential_script(distro, node.role)?;
  log(&node.server, "read what lets another node in");
  let credential = node.server.run(&script).await;
  let credential = credential.with_context(|| format!("on {}", node.server.address))?;
  // Tools may print notes before it.
  let credential = credential.lines().last().unwrap_or_default().trim();
  if credential.is_empty() {
    bail!("{} has no token for new nodes", node.server.address);
  }
  let script = join_script(distro, node.role, &node.api, credential)?;
  log(
    &node.machine,
    &format!("install {} and join the cluster", distro.label()),
  );
  let joined = node.machine.run(&script).await;
  joined.with_context(|| format!("on {}", node.machine.address))?;
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn tokens_and_addresses_cannot_run_anything() {
    let script = join_script(Distro::K3s, NodeRole::Worker, "https://a:6443'; reboot", "t'; reboot").unwrap();
    assert!(script.contains(r"K3S_TOKEN='t'\''; reboot'"), "{script}");
    assert!(script.contains(r"K3S_URL='https://a:6443'\''; reboot'"), "{script}");
  }

  #[test]
  fn kubeadm_runs_only_its_own_command() {
    let join = |credential| join_script(Distro::Kubeadm, NodeRole::Worker, "", credential);
    assert!(join("kubeadm join 10.0.0.1:6443 --token a.b").is_ok());
    for wrong in ["reboot", "kubeadm join a; reboot", "kubeadm join a\nreboot"] {
      assert!(join(wrong).is_err(), "{wrong}");
    }
  }

  #[test]
  fn control_planes_get_the_certificates() {
    let script = credential_script(Distro::Kubeadm, NodeRole::ControlPlane).unwrap();
    assert!(script.contains("--certificate-key"));
    assert!(credential_script(Distro::Eks, NodeRole::Worker).is_err());
  }

  #[cfg(unix)]
  #[test]
  fn scripts_are_valid_shell() {
    let mut scripts = Vec::new();
    for role in [NodeRole::Worker, NodeRole::ControlPlane] {
      for distro in [Distro::K3s, Distro::Kubeadm] {
        scripts.push(credential_script(distro, role).unwrap());
        scripts.push(join_script(distro, role, "https://a:6443", "kubeadm join a").unwrap());
      }
    }
    for script in scripts {
      let checked = std::process::Command::new("sh").args(["-n", "-c", &script]).output();
      assert!(checked.unwrap().status.success(), "{script}");
    }
  }
}
