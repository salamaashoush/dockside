//! Log lines, wherever they come from: what they say, how bad it is and when
//! it was.

mod ansi;
mod line;
mod reader;

use std::sync::Arc;

pub use ansi::{AnsiColor, AnsiStyle};
pub use line::{Level, LogLine, Mark};
pub use reader::LogReader;

/// Something that was written, which needn't end where a line does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogChunk {
  /// Which of several wrote it.
  pub source: Option<Arc<str>>,
  pub bytes: Vec<u8>,
}

impl LogChunk {
  pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
    Self {
      source: None,
      bytes: bytes.into(),
    }
  }

  #[must_use]
  pub fn from_source(mut self, source: &Arc<str>) -> Self {
    self.source = Some(Arc::clone(source));
    self
  }
}
