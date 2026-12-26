//! Interactive session: a child process on a PTY, displayed by the shared
//! terminal actor in [`super::vt`].

use std::io::Read;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;

use anyhow::{Result, anyhow};
use dockside_core::process::find_binary;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tokio::sync::oneshot;

use super::content::{KeyInput, MouseInput, TerminalColors, TerminalSessionType, TerminalShared};
use super::vt::{self, Cmd, Pty};
use super::{ResizeCallback, TerminalSource};

const INITIAL_SIZE: (u16, u16) = (120, 40);

pub struct PtyTerminal {
  tx: Sender<Cmd>,
  shared: Arc<TerminalShared>,
}

impl PtyTerminal {
  pub fn new(session: &TerminalSessionType) -> Result<Self> {
    let (cols, rows) = INITIAL_SIZE;
    let pair = native_pty_system()
      .openpty(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
      })
      .map_err(|e| anyhow!("openpty failed: {e}"))?;

    let (program, args) = session.command_line();
    // Apps started from the Finder or a launcher don't inherit the shell's
    // PATH, so look where these tools are usually installed.
    let executable = find_binary(program).unwrap_or_else(|| program.into());
    let mut command = CommandBuilder::new(executable);
    command.args(args);
    command.env("TERM", "xterm-256color");
    if matches!(session, TerminalSessionType::ColimaSsh { .. }) {
      // Colima enters the current folder inside the machine too, and gives up
      // if that one isn't shared with it.
      command.cwd("/");
    }
    let mut child = pair
      .slave
      .spawn_command(command)
      .map_err(|e| anyhow!("failed to start {program}: {e}"))?;
    // The reader only sees end of file once every slave handle is gone.
    drop(pair.slave);

    let writer = pair
      .master
      .take_writer()
      .map_err(|e| anyhow!("opening session input failed: {e}"))?;
    let reader = pair
      .master
      .try_clone_reader()
      .map_err(|e| anyhow!("opening session output failed: {e}"))?;

    let shared = Arc::new(TerminalShared::default());
    let (tx, rx) = mpsc::channel();

    let reader_tx = tx.clone();
    thread::Builder::new()
      .name("dockside-pty-reader".into())
      .spawn(move || read_output(reader, &reader_tx))?;

    let actor_shared = Arc::clone(&shared);
    let pty = Pty {
      master: pair.master,
      writer,
    };
    thread::Builder::new().name("dockside-terminal".into()).spawn(move || {
      vt::run(&rx, INITIAL_SIZE, Some(pty), &actor_shared);
      if let Err(err) = child.kill() {
        tracing::debug!("session already ended: {err}");
      }
      if let Err(err) = child.wait() {
        tracing::debug!("reaping session failed: {err}");
      }
    })?;

    Ok(Self { tx, shared })
  }

  // The actor stops receiving once the session ends; input after that has
  // nowhere to go.
  fn send(&self, cmd: Cmd) {
    self.tx.send(cmd).ok();
  }
}

impl Drop for PtyTerminal {
  fn drop(&mut self) {
    self.send(Cmd::Shutdown);
  }
}

impl TerminalSource for PtyTerminal {
  fn shared(&self) -> &Arc<TerminalShared> {
    &self.shared
  }
  fn scroll_by(&self, delta: isize) {
    self.send(Cmd::ScrollDelta(delta));
  }
  fn scroll_to_bottom(&self) {
    self.send(Cmd::ScrollToBottom);
  }
  fn resize_callback(&self) -> ResizeCallback {
    let tx = self.tx.clone();
    Arc::new(move |cols, rows| {
      tx.send(Cmd::Resize { cols, rows }).ok();
    })
  }
  fn send_key(&self, input: KeyInput) {
    self.send(Cmd::Key(input));
  }
  fn paste(&self, text: String) {
    self.send(Cmd::Paste(text));
  }
  fn send_mouse(&self, input: MouseInput) {
    self.send(Cmd::Mouse(input));
  }
  fn set_colors(&self, colors: TerminalColors) {
    self.send(Cmd::Colors(Box::new(colors)));
  }
  fn find(&self, text: String) {
    self.send(Cmd::Find(text));
  }
  fn find_next(&self, is_above: bool) {
    self.send(Cmd::FindNext { is_above });
  }
  fn clear(&self) {
    self.send(Cmd::Clear);
  }
  fn read_all(&self, then: oneshot::Sender<String>) {
    self.send(Cmd::ReadAll(then));
  }
}

fn read_output(mut reader: Box<dyn Read + Send>, tx: &Sender<Cmd>) {
  let mut buf = [0u8; 16 * 1024];
  loop {
    match reader.read(&mut buf) {
      Ok(0) => break,
      Ok(n) => {
        if tx.send(Cmd::Output(buf[..n].to_vec())).is_err() {
          return;
        }
      }
      Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
      // Linux reports a closed PTY as EIO rather than end of file.
      Err(_) => break,
    }
  }
  tx.send(Cmd::Shutdown).ok();
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::time::{Duration, Instant};

  fn screen_text(terminal: &PtyTerminal) -> String {
    terminal
      .shared()
      .content()
      .lines
      .iter()
      .flat_map(|line| line.cells.iter().map(|c| c.char))
      .filter(|c| *c != '\0')
      .collect()
  }

  fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
      assert!(Instant::now() < deadline, "timed out waiting for {what}");
      thread::sleep(Duration::from_millis(5));
    }
  }

  #[test]
  fn echoes_input_and_keeps_the_last_screen_after_exit() {
    let session = TerminalSessionType::custom_command(
      "sh".into(),
      vec!["-c".into(), "printf ready; read line; printf 'got:%s' \"$line\"".into()],
    );
    let terminal = PtyTerminal::new(&session).unwrap();
    wait_until("prompt", || screen_text(&terminal).contains("ready"));
    terminal.paste("hello".into());
    terminal.send_key(KeyInput {
      key: "enter".into(),
      ..KeyInput::default()
    });
    wait_until("exit", || terminal.shared().is_closed());
    assert!(screen_text(&terminal).contains("got:hello"));
    assert_eq!(terminal.shared().error(), None);
  }
}
