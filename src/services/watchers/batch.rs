use std::collections::HashSet;
use std::hash::Hash;
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Collects changes that arrive close together. The window starts at the first
/// change, so a source that never goes quiet is still reported.
pub struct ChangeBatches<T> {
  changes: UnboundedReceiver<T>,
  window: Duration,
}

impl<T: Eq + Hash> ChangeBatches<T> {
  pub fn new(window: Duration) -> (UnboundedSender<T>, Self) {
    let (sender, changes) = unbounded_channel();
    (sender, Self { changes, window })
  }

  /// The next batch, or `None` once every sender is gone.
  pub async fn next(&mut self) -> Option<HashSet<T>> {
    let mut batch = HashSet::from([self.changes.recv().await?]);
    let window = tokio::time::sleep(self.window);
    tokio::pin!(window);
    loop {
      tokio::select! {
        () = &mut window => return Some(batch),
        change = self.changes.recv() => match change {
          Some(change) => { batch.insert(change); }
          None => return Some(batch),
        },
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test(start_paused = true)]
  async fn repeated_changes_become_one_batch() {
    let (sender, mut batches) = ChangeBatches::new(Duration::from_millis(250));
    for change in ["pods", "pods", "nodes"] {
      sender.send(change).unwrap();
    }
    assert_eq!(batches.next().await, Some(HashSet::from(["pods", "nodes"])));
    drop(sender);
    assert_eq!(batches.next().await, None);
  }

  #[tokio::test(start_paused = true)]
  async fn a_source_that_never_pauses_is_still_reported() {
    let (sender, mut batches) = ChangeBatches::new(Duration::from_millis(250));
    tokio::spawn(async move {
      while sender.send("pods").is_ok() {
        tokio::time::sleep(Duration::from_millis(10)).await;
      }
    });
    let batch = tokio::time::timeout(Duration::from_secs(1), batches.next()).await;
    assert_eq!(batch, Ok(Some(HashSet::from(["pods"]))));
  }
}
