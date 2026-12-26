//! Read-only terminal: renders container, pod and build output with the same
//! grid as an interactive session, without a PTY or child process.

use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;

use anyhow::Result;

use tokio::sync::oneshot;

use super::content::{TerminalColors, TerminalShared};
use super::vt::{self, Cmd};
use super::{ResizeCallback, TerminalSource};

pub struct LogStream {
  tx: Sender<Cmd>,
  shared: Arc<TerminalShared>,
}

impl LogStream {
  pub fn new(cols: u16, rows: u16) -> Result<Self> {
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(TerminalShared::default());
    let actor_shared = Arc::clone(&shared);
    thread::Builder::new()
      .name("dockside-log-stream".into())
      .spawn(move || vt::run(&rx, (cols, rows), None, &actor_shared))?;
    Ok(Self { tx, shared })
  }

  pub fn feed_bytes(&self, bytes: Vec<u8>) {
    self.send(Cmd::Output(bytes));
  }

  fn send(&self, cmd: Cmd) {
    self.tx.send(cmd).ok();
  }
}

impl Drop for LogStream {
  fn drop(&mut self) {
    self.send(Cmd::Shutdown);
  }
}

impl TerminalSource for LogStream {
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
