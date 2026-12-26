mod builds;
mod client;
mod compose;
mod containers;
mod credentials;
mod daemon_config;
mod health;
mod images;
mod model_runner;
mod networks;
mod project_logs;
mod scan;
mod stats;
mod system;
mod volumes;
mod watch;

pub use builds::{BuildDetails, BuildRecord, BuildStatus, BuildStep};
pub use client::*;
pub use compose::*;
pub use containers::*;
pub use daemon_config::{DaemonConfig, DaemonConfigFile};
pub use health::readable_output;
pub use images::*;
pub use model_runner::*;
pub use networks::*;
pub use scan::*;
pub use stats::*;
pub use system::*;
pub(crate) use volumes::VOLUME_MOUNT;
pub use volumes::*;
pub use watch::DockerChange;

/// The contents of a file, for sending without holding all of it in memory.
fn file_chunks(file: tokio::fs::File) -> impl futures::Stream<Item = std::io::Result<bytes::Bytes>> + Send + 'static {
  use tokio::io::AsyncReadExt as _;
  futures::stream::try_unfold(file, |mut file| async move {
    let mut chunk = bytes::BytesMut::with_capacity(64 * 1024);
    let read = file.read_buf(&mut chunk).await?;
    Ok((read > 0).then(|| (chunk.freeze(), file)))
  })
}
