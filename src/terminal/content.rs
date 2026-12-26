//! Platform-independent terminal model: what a session runs, and the screen
//! snapshot the renderer draws.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(unix)]
use dockside_core::files::shell_quote;
use dockside_core::kubernetes::ClusterSession;
use parking_lot::Mutex;
use tokio::sync::Notify;

use super::selection::RowSpan;

/// How to open a shell, where there is a choice.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellOptions {
  pub is_root: bool,
  /// The folder to begin in.
  pub folder: Option<String>,
  /// Bring a shell along, for containers that have none.
  pub is_debug: bool,
}

/// Has a shell, and nothing else that is missing where there isn't one.
#[cfg(unix)]
const DEBUG_IMAGE: &str = "busybox:stable";

/// Type of terminal session
#[derive(Debug, Clone)]
pub enum TerminalSessionType {
  /// SSH into a Colima VM
  ColimaSsh {
    profile: Option<String>,
    options: ShellOptions,
  },
  /// Exec into a Docker container
  DockerExec {
    /// The engine that runs it, in the form `DOCKER_HOST` takes.
    host: String,
    container_id: String,
    shell: Option<String>,
    options: ShellOptions,
  },
  /// Exec into a Kubernetes pod
  KubectlExec {
    cluster: ClusterSession,
    pod_name: String,
    namespace: String,
    container: Option<String>,
    shell: Option<String>,
    options: ShellOptions,
  },
  #[cfg(test)]
  /// Run an arbitrary command (e.g. `colima model serve …`).
  Custom { program: String, args: Vec<String> },
}

/// Finds the first shell a container has, starting with `preferred`.
#[cfg(unix)]
fn first_shell(preferred: Option<&str>) -> String {
  let shells = preferred.into_iter().chain(["bash", "zsh", "ash", "sh"]);
  let searches: Vec<String> = shells.map(|shell| format!("command -v {shell}")).collect();
  format!("$({})", searches.join(" || "))
}

impl TerminalSessionType {
  pub fn colima_ssh(profile: Option<String>) -> Self {
    Self::ColimaSsh {
      profile,
      options: ShellOptions::default(),
    }
  }

  pub fn docker_exec(host: String, container_id: String, shell: Option<String>) -> Self {
    Self::DockerExec {
      host,
      container_id,
      shell,
      options: ShellOptions::default(),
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
      options: ShellOptions::default(),
    }
  }

  #[must_use]
  pub fn with(mut self, chosen: ShellOptions) -> Self {
    match &mut self {
      Self::ColimaSsh { options, .. } | Self::DockerExec { options, .. } | Self::KubectlExec { options, .. } => {
        *options = chosen;
      }
      #[cfg(test)]
      Self::Custom { .. } => {}
    }
    self
  }

  /// Whether root can be asked for.
  pub fn can_be_root(&self) -> bool {
    matches!(self, Self::ColimaSsh { .. } | Self::DockerExec { .. })
  }

  /// Whether a shell can be brought along.
  pub fn can_debug(&self) -> bool {
    matches!(self, Self::DockerExec { .. } | Self::KubectlExec { .. })
  }

  #[cfg(test)]
  pub fn custom_command(program: String, args: Vec<String>) -> Self {
    Self::Custom { program, args }
  }

  /// Program and arguments that start the session.
  #[cfg(unix)]
  pub(super) fn command_line(&self) -> (&str, Vec<String>) {
    match self {
      Self::ColimaSsh { profile, options } => {
        let profile = profile.as_deref().unwrap_or("default");
        // Started from the root folder, so go home otherwise.
        let folder = options.folder.as_deref().map(shell_quote).unwrap_or_default();
        let shell = if options.is_root {
          "sudo -s"
        } else {
          r#""${SHELL:-sh}" -l"#
        };
        let script = format!("cd {folder}; exec {shell}");
        let args = ["--profile", profile, "ssh", "--", "sh", "-c", &script];
        ("colima", args.map(String::from).to_vec())
      }
      Self::DockerExec {
        host,
        container_id: id,
        options,
        ..
      } if options.is_debug => {
        let args = [
          &format!("--host={host}"),
          "run",
          "--rm",
          "-it",
          "--label=dev.dockside.helper=true",
          &format!("--pid=container:{id}"),
          &format!("--network=container:{id}"),
          &format!("--volumes-from={id}"),
          // Without it the files of the other container can't be reached.
          "--cap-add=SYS_PTRACE",
          "-e",
          "TERM=xterm-256color",
          DEBUG_IMAGE,
          "sh",
          "-c",
          "cd /proc/1/root 2>/dev/null; exec sh",
        ];
        ("docker", args.map(String::from).to_vec())
      }
      Self::DockerExec {
        host,
        container_id,
        shell,
        options,
      } => {
        // Without this docker uses whichever context is active in the shell.
        let mut args = vec![
          format!("--host={host}"),
          "exec".to_string(),
          "-it".to_string(),
          "-e".to_string(),
          "TERM=xterm-256color".to_string(),
        ];
        if options.is_root {
          args.push("--user=0".to_string());
        }
        if let Some(folder) = &options.folder {
          args.push(format!("--workdir={folder}"));
        }
        args.extend([
          container_id.clone(),
          "sh".to_string(),
          "-c".to_string(),
          format!("exec {}", first_shell(shell.as_deref())),
        ]);
        ("docker", args)
      }
      Self::KubectlExec {
        cluster,
        pod_name,
        namespace,
        container,
        shell,
        options,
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
        if options.is_debug {
          args.extend(["debug", "-it", "--profile=general", "-n"].map(String::from));
          args.extend([namespace.clone(), pod_name.clone(), format!("--image={DEBUG_IMAGE}")]);
          args.extend(container.iter().map(|name| format!("--target={name}")));
          args.extend(["--", "sh"].map(String::from));
          return ("kubectl", args);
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
        args.extend([
          "sh".to_string(),
          "-c".to_string(),
          format!("TERM=xterm-256color exec {}", first_shell(shell.as_deref())),
        ]);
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
  /// What the program calls itself, if it does.
  pub title: String,
  /// The program wants to know what the mouse does.
  pub takes_mouse: bool,
  /// The program draws all of the screen, so there is nothing to scroll.
  pub is_full_screen: bool,
  /// Where the text that is looked for is in the viewport.
  pub matches: Vec<RowSpan>,
  pub current_match: Vec<RowSpan>,
  /// The match that was jumped to last, from the newest, and how many there
  /// are.
  pub found: (Option<usize>, usize),
}

/// The colors programs choose from by number, and those they don't choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalColors {
  pub foreground: (u8, u8, u8),
  pub background: (u8, u8, u8),
  pub named: [(u8, u8, u8); 16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
  Press,
  Release,
  Move,
}

/// Something done with the mouse, for programs that ask for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseInput {
  pub action: MouseAction,
  /// As the wheel counts too, which is 4 upwards and 5 downwards.
  pub button: Option<u8>,
  pub col: usize,
  pub row: usize,
  pub ctrl: bool,
  pub alt: bool,
  pub shift: bool,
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
  fn shells_open_as_asked() {
    let docker = TerminalSessionType::docker_exec("unix:///x".into(), "abc".into(), None);
    let options = ShellOptions {
      is_root: true,
      folder: Some("/srv/my app".into()),
      is_debug: false,
    };
    let args = docker.clone().with(options.clone()).command_line().1;
    let id = args.iter().position(|arg| arg == "abc").unwrap();
    for option in ["--user=0", "--workdir=/srv/my app"] {
      assert!(args[..id].iter().any(|arg| arg == option), "{args:?}");
    }
    let machine = TerminalSessionType::colima_ssh(None).with(options).command_line().1;
    assert_eq!(machine.last().unwrap(), "cd '/srv/my app'; exec sudo -s");

    let debug = ShellOptions {
      is_debug: true,
      ..ShellOptions::default()
    };
    let args = docker.with(debug.clone()).command_line().1;
    assert!(args.iter().any(|arg| arg == "--pid=container:abc"));
    let pod = TerminalSessionType::kubectl_exec(
      ClusterSession::default(),
      "web".into(),
      "shop".into(),
      Some("app".into()),
      None,
    );
    let args = pod.with(debug).command_line().1;
    assert_eq!(args[0], "debug");
    assert!(args.iter().any(|arg| arg == "--target=app"));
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
