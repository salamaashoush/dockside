use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::mpsc::Receiver;

use super::{Level, LogChunk, LogLine};

/// Lines read at once, at most, so that the first show without waiting for
/// all of a long log.
const BATCH: usize = 5_000;

#[derive(Default)]
struct Unfinished {
  bytes: Vec<u8>,
  level: Option<Level>,
}

/// Puts what was written together into lines.
pub struct LogReader {
  chunks: Receiver<LogChunk>,
  unfinished: HashMap<Option<Arc<str>>, Unfinished>,
}

impl LogReader {
  pub fn new(chunks: Receiver<LogChunk>) -> Self {
    Self {
      chunks,
      unfinished: HashMap::new(),
    }
  }

  /// Wait for something to be written, and read all there is. No lines mean
  /// that there won't be more.
  pub async fn next(&mut self) -> Vec<LogLine> {
    let mut lines = Vec::new();
    while lines.is_empty() {
      let Some(chunk) = self.chunks.recv().await else {
        return self.finish();
      };
      self.read(&chunk, &mut lines);
      while lines.len() < BATCH
        && let Ok(chunk) = self.chunks.try_recv()
      {
        self.read(&chunk, &mut lines);
      }
    }
    lines
  }

  fn read(&mut self, chunk: &LogChunk, lines: &mut Vec<LogLine>) {
    let unfinished = self.unfinished.entry(chunk.source.clone()).or_default();
    unfinished.bytes.extend_from_slice(&chunk.bytes);
    let Some(end) = unfinished.bytes.iter().rposition(|byte| *byte == b'\n') else {
      return;
    };
    let rest = unfinished.bytes.split_off(end + 1);
    let whole = std::mem::replace(&mut unfinished.bytes, rest);
    for line in whole[..end].split(|byte| *byte == b'\n') {
      lines.push(unfinished.line(line, chunk.source.clone()));
    }
  }

  fn finish(&mut self) -> Vec<LogLine> {
    let unfinished = self.unfinished.drain().filter(|(_, rest)| !rest.bytes.is_empty());
    unfinished
      .map(|(source, mut rest)| {
        let bytes = std::mem::take(&mut rest.bytes);
        rest.line(&bytes, source)
      })
      .collect()
  }
}

impl Unfinished {
  fn line(&mut self, bytes: &[u8], source: Option<Arc<str>>) -> LogLine {
    let text = String::from_utf8_lossy(bytes);
    let mut line = LogLine::parse(text.trim_end_matches('\r'), source);
    if line.is_continued() {
      line.level = self.level;
    } else {
      self.level = line.level;
    }
    line
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn lines_come_whole_and_from_one_source() {
    let (sender, chunks) = tokio::sync::mpsc::channel(8);
    let (a, b): (Arc<str>, Arc<str>) = ("a".into(), "b".into());
    let write = |text: &str, source: &Arc<str>| LogChunk::new(text).from_source(source);
    sender.send(write("ERROR: on", &a)).await.unwrap();
    sender.send(write("other\nhal", &b)).await.unwrap();
    sender.send(write("e\r\n  at x\nfine\n", &a)).await.unwrap();
    let mut reader = LogReader::new(chunks);
    let lines = reader.next().await;
    let shown: Vec<_> = lines
      .iter()
      .map(|line| (line.source.as_deref().unwrap(), &*line.text, line.level))
      .collect();
    let error = Some(Level::Error);
    assert_eq!(
      shown,
      [
        ("b", "other", None),
        ("a", "ERROR: one", error),
        ("a", "  at x", error),
        ("a", "fine", None),
      ]
    );
    drop(sender);
    assert_eq!(&*reader.next().await[0].text, "hal");
    assert_eq!(reader.next().await, []);
  }
}
