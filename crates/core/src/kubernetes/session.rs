use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use tokio::sync::Mutex;

use super::KubeClient;

/// Which cluster to act on. Captured when the user acts, so work already under
/// way keeps its target when the active context changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ClusterSession {
  /// Overrides `$KUBECONFIG` and the default locations.
  pub kubeconfig: Option<PathBuf>,
  /// `None` means the kubeconfig's own `current-context`.
  pub context: Option<String>,
}

/// Connected clients by session. Connecting parses the kubeconfig and probes
/// the server, which is too slow to repeat for every request.
#[derive(Clone, Default)]
pub struct ClusterPool {
  clients: Arc<Mutex<HashMap<ClusterSession, KubeClient>>>,
}

impl ClusterPool {
  pub async fn client(&self, session: &ClusterSession) -> Result<KubeClient> {
    if let Some(client) = self.clients.lock().await.get(session) {
      return Ok(client.clone());
    }
    // Connect without the lock: an unreachable cluster must not hold up others.
    let client = KubeClient::connect_to(session).await?;
    self.clients.lock().await.insert(session.clone(), client.clone());
    Ok(client)
  }

  /// Reconnect on next use, picking up new addresses and credentials.
  pub async fn forget(&self, session: &ClusterSession) {
    self.clients.lock().await.remove(session);
  }

  /// Drop every connection, for when the kubeconfig itself changed.
  pub async fn clear(&self) {
    self.clients.lock().await.clear();
  }
}
