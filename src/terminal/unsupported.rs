//! Terminal backends for platforms without a libghostty build. Constructors
//! fail, and `TerminalView` shows the reason.

use std::sync::Arc;

use anyhow::{Result, bail};

use super::content::{TerminalSessionType, TerminalShared};
use super::{ResizeCallback, TerminalSource};

const UNSUPPORTED: &str = "Terminal is not supported on this platform yet";

macro_rules! unsupported_backend {
  ($name:ident) => {
    pub struct $name {
      shared: Arc<TerminalShared>,
    }

    impl TerminalSource for $name {
      fn shared(&self) -> &Arc<TerminalShared> {
        &self.shared
      }
      fn scroll_by(&self, _delta: isize) {}
      fn scroll_to_bottom(&self) {}
      fn resize_callback(&self) -> ResizeCallback {
        Arc::new(|_, _| {})
      }
    }
  };
}

unsupported_backend!(PtyTerminal);
unsupported_backend!(LogStream);

impl PtyTerminal {
  pub fn new(_session: &TerminalSessionType) -> Result<Self> {
    bail!(UNSUPPORTED)
  }
}

impl LogStream {
  pub fn new(_cols: u16, _rows: u16) -> Result<Self> {
    bail!(UNSUPPORTED)
  }

  pub fn feed_bytes(&self, _bytes: Vec<u8>) {}
}
