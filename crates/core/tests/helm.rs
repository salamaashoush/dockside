//! Reading and changing releases of a real cluster. Set
//! `DOCKSIDE_TEST_KUBECONFIG` to the kubeconfig of one where Helm installed
//! `storefront` into the namespace `shop` and upgraded it. Helm has to be on
//! the path.

use dockside_core::kubernetes::{ClusterSession, KubeClient, roll_back_release};

#[tokio::test]
async fn releases_are_listed_and_rolled_back() {
  let Ok(kubeconfig) = std::env::var("DOCKSIDE_TEST_KUBECONFIG") else {
    return;
  };
  let session = ClusterSession {
    kubeconfig: Some(kubeconfig.into()),
    context: None,
  };
  let client = KubeClient::connect_to(&session).await.unwrap();
  let find = || async {
    let releases = client.list_releases(None).await.unwrap();
    releases
      .into_iter()
      .find(|release| release.name == "storefront")
      .unwrap()
  };
  let before = find().await;
  assert_eq!((before.namespace.as_str(), before.status()), ("shop", "deployed"));
  assert_eq!(before.chart, "web");
  assert!(before.objects.iter().any(|object| object.kind == "Deployment"));
  let values = client.release_values("shop", "storefront", before.revision()).await;
  assert!(values.unwrap().contains("replicaCount: 1"));
  let manifest = client.release_manifest("shop", "storefront", before.revision()).await;
  assert!(manifest.unwrap().contains("kind: Service"));

  let previous = before.previous().unwrap();
  roll_back_release(&session, "shop", "storefront", previous)
    .await
    .unwrap();
  let after = find().await;
  assert_eq!(after.revision(), before.revision() + 1);
  assert_eq!(after.previous(), Some(before.revision()));
}
