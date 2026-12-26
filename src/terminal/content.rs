//! Platform-independent terminal model: what a session runs, and the screen
//! snapshot the renderer draws.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dockside_core::kubernetes::ClusterSession;
use parking_lot::Mutex;
use tokio::sync::Notify;

/// Type of terminal session
#[derive(Debug, Clone)]
pub enum TerminalSessionType {
  /// SSH into a Colima VM
  ColimaSsh { profile: Option<String> },
  /// Exec into a Docker container
  DockerExec {
    /// The engine that runs it, in the form `DOCKER_HOST` takes.
    host: String,
    container_id: String,
    shell: Option<String>,
  },
  /// Exec into a Kubernetes pod
  KubectlExec {
    cluster: ClusterSession,
    pod_name: String,
    namespace: String,
    container: Option<String>,
    shell: Option<String>,
  },
  #[cfg(test)]
  /// Run an arbitrary command (e.g. `colima model serve …`).
  Custom { program: String, args: Vec<String> },
}

impl TerminalSessionType {
  pub fn colima_ssh(profile: Option<String>) -> Self {
    Self::ColimaSsh { profile }
  }

  pub fn docker_exec(host: String, container_id: String, shell: Option<String>) -> Self {
    Self::DockerExec {
      host,
      container_id,
      shell,
    }
  }

  pub fn kubectl_exec(
    cluster: ClusterSession,
    pod_name: String,
    namespace: String,
    container: Option<String>,
    shell: Option<String>,
  ) -> Self {
    Self::KubectlExec {
      cluster,
      pod_name,
      namespace,
      container,
      shell,
    }
  }

  #[cfg(test)]
  pub fn custom_command(program: String, args: Vec<String>) -> Self {
    Self::Custom { program, args }
  }

  /// Program and arguments that start the session.
  #[cfg(unix)]
  pub(super) fn command_line(&self) -> (&str, Vec<String>) {
    match self {
      Self::ColimaSsh { profile } => {
        let profile = profile.as_deref().unwrap_or("default");
        // Started from the root folder, so go home first.
        let shell = r#"cd; exec "${SHELL:-sh}" -l"#;
        let args = ["--profile", profile, "ssh", "--", "sh", "-c", shell];
        ("colima", args.map(String::from).to_vec())
      }
      Self::DockerExec {
        host,
        container_id,
        shell,
      } => {
        // Without this docker uses whichever context is active in the shell.
        let mut args = vec![
          format!("--host={host}"),
          "exec".to_string(),
          "-it".to_string(),
          "-e".to_string(),
          "TERM=xterm-256color".to_string(),
          container_id.clone(),
        ];
        if let Some(sh) = shell {
          args.push(sh.clone());
        } else {
          args.push("sh".to_string());
          args.push("-c".to_string());
          args.push("exec $(command -v bash || command -v zsh || command -v ash || command -v sh)".to_string());
        }
        ("docker", args)
      }
      Self::KubectlExec {
        cluster,
        pod_name,
        namespace,
        container,
        shell,
      } => {
        // Without these kubectl uses its own default cluster, whatever the app
        // is showing.
        let mut args = Vec::new();
        if let Some(path) = &cluster.kubeconfig {
          args.push(format!("--kubeconfig={}", path.display()));
        }
        if let Some(context) = &cluster.context {
          args.push(format!("--context={context}"));
        }
        args.extend([
          "exec".to_string(),
          "-it".to_string(),
          "-n".to_string(),
          namespace.clone(),
        ]);
        if let Some(c) = container {
          args.push("-c".to_string());
          args.push(c.clone());
        }
        args.push(pod_name.clone());
        args.push("--".to_string());
        if let Some(sh) = shell {
          args.push("sh".to_string());
          args.push("-c".to_string());
          args.push(format!("TERM=xterm-256color exec {sh}"));
        } else {
          args.push("sh".to_string());
          args.push("-c".to_string());
          args.push(
            "TERM=xterm-256color exec $(command -v bash || command -v zsh || command -v ash || command -v sh)"
              .to_string(),
          );
        }
        ("kubectl", args)
      }
      #[cfg(test)]
      Self::Custom { program, args } => (program.as_str(), args.clone()),
    }
  }
}

/// A terminal cell. `fg` / `bg` are `None` when the cell uses the terminal
/// default, so the renderer can substitute the app theme.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerminalCell {
  /// Base codepoint; `'\0'` for a blank cell or the tail of a wide character.
  pub char: char,
  /// Full grapheme cluster when it has more than one codepoint.
  pub cluster: Option<Box<str>>,
  pub fg: Option<(u8, u8, u8)>,
  pub bg: Option<(u8, u8, u8)>,
  pub bold: bool,
  pub italic: bool,
  pub underline: bool,
  pub strikethrough: bool,
  pub dim: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TerminalLine {
  pub cells: Vec<TerminalCell>,
}

/// Viewport snapshot plus its position in the scrollback.
#[derive(Debug, Clone, Default)]
pub struct TerminalContent {
  pub lines: Vec<TerminalLine>,
  pub cursor_row: usize,
  pub cursor_col: usize,
  pub cursor_visible: bool,
  /// Rows above the viewport. Selections are anchored to this.
  pub top_row: usize,
  /// Scrollback plus the active screen.
  pub total_rows: usize,
}

/// A key press, before the terminal's current modes decide its encoding.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyInput {
  /// GPUI key name, e.g. `a`, `enter`, `up`.
  pub key: String,
  /// Text the key produced under the active keyboard layout.
  pub text: Option<String>,
  pub ctrl: bool,
  pub alt: bool,
  pub shift: bool,
}

/// State published by a terminal backend and read by the view.
#[derive(Default)]
pub struct TerminalShared {
  content: Mutex<Arc<TerminalContent>>,
  error: Mutex<Option<String>>,
  closed: AtomicBool,
  changed: Notify,
}

impl TerminalShared {
  pub fn content(&self) -> Arc<TerminalContent> {
    Arc::clone(&self.content.lock())
  }

  pub fn error(&self) -> Option<String> {
    self.error.lock().clone()
  }

  pub fn is_closed(&self) -> bool {
    self.closed.load(Ordering::Acquire)
  }

  /// Resolves after the next publish. A publish with nobody waiting is
  /// remembered, so none is missed between two calls.
  pub async fn changed(&self) {
    self.changed.notified().await;
  }

  #[cfg(unix)]
  pub(super) fn publish(&self, content: TerminalContent) {
    *self.content.lock() = Arc::new(content);
    self.changed.notify_one();
  }

  #[cfg(unix)]
  pub(super) fn fail(&self, error: &anyhow::Error) {
    *self.error.lock() = Some(error.to_string());
    self.changed.notify_one();
  }

  #[cfg(unix)]
  pub(super) fn close(&self) {
    self.closed.store(true, Ordering::Release);
    self.changed.notify_one();
  }
}

#[cfg(all(test, unix))]
mod tests {
  use super::*;

  #[cfg(unix)]
  #[test]
  fn a_container_shell_runs_on_its_own_engine() {
    let session = TerminalSessionType::docker_exec("unix:///run/other.sock".into(), "abc".into(), None);
    let (program, args) = session.command_line();
    assert_eq!(
      (program, args[0].as_str(), args[1].as_str()),
      ("docker", "--host=unix:///run/other.sock", "exec")
    );
  }

  #[test]
  fn pod_shells_open_on_the_selected_cluster() {
    let cluster = ClusterSession {
      kubeconfig: Some("/tmp/config".into()),
      context: Some("staging".into()),
    };
    let session = TerminalSessionType::kubectl_exec(cluster, "web".into(), "shop".into(), Some("nginx".into()), None);
    let (program, args) = session.command_line();
    assert_eq!(program, "kubectl");
    assert_eq!(
      args[..8],
      [
        "--kubeconfig=/tmp/config",
        "--context=staging",
        "exec",
        "-it",
        "-n",
        "shop",
        "-c",
        "nginx"
      ]
    );
  }
}
