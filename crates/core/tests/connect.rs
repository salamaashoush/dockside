//! Run against a real cluster on localhost, named by
//! `DOCKSIDE_TEST_KUBECONFIG`.

use dockside_core::kubernetes::{ClusterSession, KubeClient};

/// The test kubeconfig with the server at `address` instead, on the same port.
fn moved_to(address: &str, dir: &std::path::Path) -> Option<ClusterSession> {
  let source = std::env::var_os("DOCKSIDE_TEST_KUBECONFIG")?;
  let config = std::fs::read_to_string(source).unwrap();
  assert!(config.contains("https://127.0.0.1:"));
  let path = dir.join(address);
  std::fs::write(
    &path,
    config.replace("https://127.0.0.1:", &format!("https://{address}:")),
  )
  .unwrap();
  Some(ClusterSession {
    kubeconfig: Some(path),
    context: None,
  })
}

#[tokio::test]
async fn localhost_only_stands_in_for_the_same_cluster() {
  let dir = tempfile::tempdir().unwrap();
  // k3s puts its service address in its certificate, but not this other one.
  let Some(same) = moved_to("10.43.0.1", dir.path()) else {
    return;
  };
  let other = moved_to("10.255.255.1", dir.path()).unwrap();
  let (same, other) = tokio::join!(KubeClient::connect_to(&same), KubeClient::connect_to(&other));
  same.unwrap().server_version().await.unwrap();
  assert!(other.is_err());
}
