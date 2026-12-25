//! Draining against a real cluster. Set `DOCKSIDE_TEST_KUBECONFIG` to the
//! kubeconfig of one whose only node may be emptied; without it there is
//! nothing to test against. It needs a pod that no controller owns:
//! `kubectl run dockside-test-alone --image=busybox -- sleep 3600`.

use dockside_core::kubernetes::{ClusterSession, KubeClient};

#[tokio::test]
async fn a_drained_node_keeps_what_nothing_would_recreate() {
  let Ok(kubeconfig) = std::env::var("DOCKSIDE_TEST_KUBECONFIG") else {
    return;
  };
  let session = ClusterSession {
    kubeconfig: Some(kubeconfig.into()),
    context: None,
  };
  let client = KubeClient::connect_to(&session).await.unwrap();
  let node = client.list_nodes().await.unwrap().remove(0).name;

  let result = client.drain_node(&node).await;
  client.set_node_unschedulable(&node, false).await.unwrap();

  let outcome = result.unwrap();
  assert!(outcome.evicted > 0);
  assert_eq!(outcome.unmanaged, ["default/dockside-test-alone"]);
  assert_eq!(outcome.refused, []);
  let pods = client.list_pods(None).await.unwrap();
  assert!(pods.iter().any(|pod| pod.name == "dockside-test-alone"));
}
